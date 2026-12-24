//! DEV407 durable Host Artifact-Generation ledger.
//!
//! Append-only, single-writer journal. A successful mutation is acknowledged
//! only after write_all + sync_all. Any ambiguous write poisons the live store.
//! Recovery fails closed on complete malformed records and truncates only an
//! unterminated final tail. Runtime process identity is never restored as live:
//! Prepared/Active records are fenced into Quarantined on reopen.
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

const MAX_LEDGER_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 64 * 1024;
const LEDGER_MAGIC: &str = "AVIC-HOST-GENERATION-LEDGER";
const LEDGER_VERSION: u64 = 2;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LedgerInstanceKey {
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerInstanceState {
    Prepared,
    Active,
    Stopped,
    Quarantined,
}

impl LedgerInstanceState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Active => "active",
            Self::Stopped => "stopped",
            Self::Quarantined => "quarantined",
        }
    }
    fn parse(value: &str) -> Option<Self> {
        match value {
            "prepared" => Some(Self::Prepared),
            "active" => Some(Self::Active),
            "stopped" => Some(Self::Stopped),
            "quarantined" => Some(Self::Quarantined),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GenerationLedgerError {
    Io {
        operation: &'static str,
        kind: io::ErrorKind,
    },
    LockUnavailable,
    NotRegularFile,
    LedgerTooLarge,
    RecordTooLarge,
    CorruptRecord,
    UnsupportedVersion,
    SequenceExhausted,
    StaleGeneration,
    SameGenerationConflict,
    PreviousGenerationNotStopped,
    UnknownInstance,
    InvalidTransition,
    CannotUnregisterUnlessStopped,
    Poisoned,
}

impl std::fmt::Display for GenerationLedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Host generation ledger error: {self:?}")
    }
}
impl std::error::Error for GenerationLedgerError {}

fn ioerr(operation: &'static str, error: io::Error) -> GenerationLedgerError {
    GenerationLedgerError::Io {
        operation,
        kind: error.kind(),
    }
}

#[derive(Clone, Debug)]
struct LedgerEntry {
    generation: u64,
    descriptor_digest: String,
    state: LedgerInstanceState,
}

pub struct HostGenerationLedger {
    file: File,
    sequence: u64,
    high_water: BTreeMap<LedgerInstanceKey, u64>,
    current: BTreeMap<LedgerInstanceKey, LedgerEntry>,
    poisoned: bool,
}

impl Drop for HostGenerationLedger {
    fn drop(&mut self) {
        // Release the exclusive writer lease at the ledger object's lifetime
        // boundary, even if a platform keeps another descriptor reference alive.
        let _ = FileExt::unlock(&self.file);
    }
}

impl HostGenerationLedger {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, GenerationLedgerError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| ioerr("create_parent", e))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                    .map_err(|e| ioerr("secure_parent", e))?;
            }
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        let file = options.open(&path).map_err(|e| ioerr("open", e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| ioerr("secure_file", e))?;
        }
        let metadata = file.metadata().map_err(|e| ioerr("metadata", e))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(GenerationLedgerError::NotRegularFile);
        }
        FileExt::try_lock_exclusive(&file).map_err(|_| GenerationLedgerError::LockUnavailable)?;
        let mut ledger = Self {
            file,
            sequence: 0,
            high_water: BTreeMap::new(),
            current: BTreeMap::new(),
            poisoned: false,
        };
        let len = ledger
            .file
            .metadata()
            .map_err(|e| ioerr("metadata_locked", e))?
            .len();
        if len > MAX_LEDGER_BYTES {
            return Err(GenerationLedgerError::LedgerTooLarge);
        }
        if len == 0 {
            ledger.append_record(serde_json::json!({
                "kind":"header", "magic":LEDGER_MAGIC, "version":LEDGER_VERSION
            }))?;
            #[cfg(unix)]
            Self::sync_parent(&path)?;
            return Ok(ledger);
        }

        let mut bytes = Vec::with_capacity(len as usize);
        ledger
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|e| ioerr("seek_recovery", e))?;
        ledger
            .file
            .read_to_end(&mut bytes)
            .map_err(|e| ioerr("read_recovery", e))?;
        if !bytes.ends_with(b"\n") {
            let last = bytes
                .iter()
                .rposition(|b| *b == b'\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            ledger
                .file
                .set_len(last as u64)
                .map_err(|e| ioerr("truncate_torn_tail", e))?;
            ledger
                .file
                .sync_all()
                .map_err(|e| ioerr("sync_torn_tail_repair", e))?;
            bytes.truncate(last);
        }
        let mut line_records = bytes.split(|b| *b == b'\n').collect::<Vec<_>>();
        if line_records.last().is_some_and(|line| line.is_empty()) {
            line_records.pop();
        }
        let mut lines = line_records.into_iter();
        let header = lines.next().ok_or(GenerationLedgerError::CorruptRecord)?;
        let header_value: serde_json::Value =
            serde_json::from_slice(header).map_err(|_| GenerationLedgerError::CorruptRecord)?;
        if header_value.get("kind").and_then(|v| v.as_str()) != Some("header")
            || header_value.get("magic").and_then(|v| v.as_str()) != Some(LEDGER_MAGIC)
        {
            return Err(GenerationLedgerError::CorruptRecord);
        }
        if header_value.get("version").and_then(|v| v.as_u64()) != Some(LEDGER_VERSION) {
            return Err(GenerationLedgerError::UnsupportedVersion);
        }
        let header_checksum = header_value
            .get("checksum")
            .and_then(|v| v.as_str())
            .ok_or(GenerationLedgerError::CorruptRecord)?
            .to_owned();
        let mut header_payload = header_value.clone();
        header_payload
            .as_object_mut()
            .ok_or(GenerationLedgerError::CorruptRecord)?
            .remove("checksum");
        let header_bytes = serde_json::to_vec(&header_payload)
            .map_err(|_| GenerationLedgerError::CorruptRecord)?;
        if hex_digest(&Sha256::digest(&header_bytes)) != header_checksum {
            return Err(GenerationLedgerError::CorruptRecord);
        }
        for line in lines {
            if line.len() > MAX_RECORD_BYTES {
                return Err(GenerationLedgerError::RecordTooLarge);
            }
            let mut value: serde_json::Value =
                serde_json::from_slice(line).map_err(|_| GenerationLedgerError::CorruptRecord)?;
            let checksum = value
                .get("checksum")
                .and_then(|v| v.as_str())
                .ok_or(GenerationLedgerError::CorruptRecord)?
                .to_owned();
            let object = value
                .as_object_mut()
                .ok_or(GenerationLedgerError::CorruptRecord)?;
            object.remove("checksum");
            let canonical =
                serde_json::to_vec(&value).map_err(|_| GenerationLedgerError::CorruptRecord)?;
            if hex_digest(&Sha256::digest(&canonical)) != checksum {
                return Err(GenerationLedgerError::CorruptRecord);
            }
            ledger.apply_recovered(&value)?;
        }

        // A process from a previous Host epoch is never assumed to remain
        // live. Fence any nonterminal registration as Quarantined durably.
        let uncertain: Vec<_> = ledger
            .current
            .iter()
            .filter(|(_, entry)| {
                matches!(
                    entry.state,
                    LedgerInstanceState::Prepared | LedgerInstanceState::Active
                )
            })
            .map(|(key, entry)| {
                (
                    key.clone(),
                    entry.generation,
                    entry.descriptor_digest.clone(),
                )
            })
            .collect();
        for (key, generation, digest) in uncertain {
            ledger.append_event(
                "state",
                &key,
                generation,
                &digest,
                Some(LedgerInstanceState::Quarantined),
            )?;
        }
        ledger
            .file
            .seek(SeekFrom::End(0))
            .map_err(|e| ioerr("seek_append", e))?;
        Ok(ledger)
    }

    #[cfg(unix)]
    fn sync_parent(path: &Path) -> Result<(), GenerationLedgerError> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| ioerr("sync_parent", e))
    }

    fn append_record(&mut self, mut value: serde_json::Value) -> Result<(), GenerationLedgerError> {
        if self.poisoned {
            return Err(GenerationLedgerError::Poisoned);
        }
        let canonical =
            serde_json::to_vec(&value).map_err(|_| GenerationLedgerError::CorruptRecord)?;
        if canonical.len() > MAX_RECORD_BYTES {
            return Err(GenerationLedgerError::RecordTooLarge);
        }
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "checksum".into(),
                serde_json::Value::String(hex_digest(&Sha256::digest(&canonical))),
            );
        } else {
            return Err(GenerationLedgerError::CorruptRecord);
        }
        let mut line =
            serde_json::to_vec(&value).map_err(|_| GenerationLedgerError::CorruptRecord)?;
        if line.len() > MAX_RECORD_BYTES {
            return Err(GenerationLedgerError::RecordTooLarge);
        }
        line.push(b'\n');
        let current_len = self
            .file
            .metadata()
            .map_err(|e| ioerr("metadata_before_append", e))?
            .len();
        if current_len.saturating_add(line.len() as u64) > MAX_LEDGER_BYTES {
            return Err(GenerationLedgerError::LedgerTooLarge);
        }
        let result = self
            .file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&line))
            .and_then(|_| self.file.sync_all());
        if let Err(error) = result {
            self.poisoned = true;
            return Err(ioerr("append_sync", error));
        }
        Ok(())
    }

    fn append_event(
        &mut self,
        kind: &str,
        key: &LedgerInstanceKey,
        generation: u64,
        digest: &str,
        state: Option<LedgerInstanceState>,
    ) -> Result<(), GenerationLedgerError> {
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(GenerationLedgerError::SequenceExhausted)?;
        let mut value = serde_json::json!({
            "kind":kind, "sequence":sequence,
            "installation_id":key.installation_id,
            "project_id":key.project_id,
            "station_id":key.station_id,
            "driver_instance_id":key.driver_instance_id,
            "generation":generation, "descriptor_digest":digest
        });
        if let Some(state) = state {
            value.as_object_mut().unwrap().insert(
                "state".into(),
                serde_json::Value::String(state.as_str().into()),
            );
        }
        self.append_record(value)?;
        self.sequence = sequence;
        self.apply_event(kind, key, generation, digest, state)
    }

    fn apply_event(
        &mut self,
        kind: &str,
        key: &LedgerInstanceKey,
        generation: u64,
        digest: &str,
        state: Option<LedgerInstanceState>,
    ) -> Result<(), GenerationLedgerError> {
        match kind {
            "register" => {
                self.high_water.insert(key.clone(), generation);
                self.current.insert(
                    key.clone(),
                    LedgerEntry {
                        generation,
                        descriptor_digest: digest.to_owned(),
                        state: state.ok_or(GenerationLedgerError::CorruptRecord)?,
                    },
                );
            }
            "state" => {
                let entry = self
                    .current
                    .get_mut(key)
                    .ok_or(GenerationLedgerError::CorruptRecord)?;
                if entry.generation != generation || entry.descriptor_digest != digest {
                    return Err(GenerationLedgerError::CorruptRecord);
                }
                entry.state = state.ok_or(GenerationLedgerError::CorruptRecord)?;
            }
            "unregister" => {
                self.current.remove(key);
            }
            _ => return Err(GenerationLedgerError::CorruptRecord),
        }
        Ok(())
    }

    fn apply_recovered(&mut self, value: &serde_json::Value) -> Result<(), GenerationLedgerError> {
        let get_str = |name: &str| {
            value
                .get(name)
                .and_then(|v| v.as_str())
                .ok_or(GenerationLedgerError::CorruptRecord)
        };
        let seq = value
            .get("sequence")
            .and_then(|v| v.as_u64())
            .ok_or(GenerationLedgerError::CorruptRecord)?;
        if self.sequence.checked_add(1) != Some(seq) {
            return Err(GenerationLedgerError::CorruptRecord);
        }
        let kind = get_str("kind")?;
        let key = LedgerInstanceKey {
            installation_id: get_str("installation_id")?.to_owned(),
            project_id: get_str("project_id")?.to_owned(),
            station_id: get_str("station_id")?.to_owned(),
            driver_instance_id: get_str("driver_instance_id")?.to_owned(),
        };
        let generation = value
            .get("generation")
            .and_then(|v| v.as_u64())
            .filter(|v| *v > 0)
            .ok_or(GenerationLedgerError::CorruptRecord)?;
        let digest = get_str("descriptor_digest")?;
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GenerationLedgerError::CorruptRecord);
        }
        let state = value
            .get("state")
            .and_then(|v| v.as_str())
            .and_then(LedgerInstanceState::parse);
        match kind {
            "register" => {
                if state != Some(LedgerInstanceState::Prepared)
                    || self.current.contains_key(&key)
                    || self
                        .high_water
                        .get(&key)
                        .is_some_and(|last| generation <= *last)
                {
                    return Err(GenerationLedgerError::CorruptRecord);
                }
                self.high_water.insert(key.clone(), generation);
            }
            "state" => {
                let old = self
                    .current
                    .get(&key)
                    .ok_or(GenerationLedgerError::CorruptRecord)?;
                let next = state.ok_or(GenerationLedgerError::CorruptRecord)?;
                let allowed = matches!(
                    (old.state, next),
                    (LedgerInstanceState::Prepared, LedgerInstanceState::Active)
                        | (LedgerInstanceState::Prepared, LedgerInstanceState::Stopped)
                        | (LedgerInstanceState::Active, LedgerInstanceState::Stopped)
                        | (LedgerInstanceState::Stopped, LedgerInstanceState::Active)
                        | (
                            LedgerInstanceState::Stopped,
                            LedgerInstanceState::Quarantined
                        )
                        | (
                            LedgerInstanceState::Prepared,
                            LedgerInstanceState::Quarantined
                        )
                        | (
                            LedgerInstanceState::Active,
                            LedgerInstanceState::Quarantined
                        )
                        | (
                            LedgerInstanceState::Quarantined,
                            LedgerInstanceState::Stopped
                        )
                );
                if old.generation != generation || old.descriptor_digest != digest || !allowed {
                    return Err(GenerationLedgerError::CorruptRecord);
                }
            }
            "unregister" => {
                let old = self
                    .current
                    .get(&key)
                    .ok_or(GenerationLedgerError::CorruptRecord)?;
                if old.generation != generation
                    || old.descriptor_digest != digest
                    || old.state != LedgerInstanceState::Stopped
                {
                    return Err(GenerationLedgerError::CorruptRecord);
                }
            }
            _ => return Err(GenerationLedgerError::CorruptRecord),
        }
        self.sequence = seq;
        self.apply_event(kind, &key, generation, digest, state)?;
        Ok(())
    }

    pub fn register(
        &mut self,
        key: LedgerInstanceKey,
        generation: u64,
        descriptor_digest: [u8; 32],
    ) -> Result<bool, GenerationLedgerError> {
        if self.poisoned {
            return Err(GenerationLedgerError::Poisoned);
        }
        if generation == 0 {
            return Err(GenerationLedgerError::StaleGeneration);
        }
        let digest = hex_digest(&descriptor_digest);
        if let Some(existing) = self.current.get(&key) {
            if generation < existing.generation {
                return Err(GenerationLedgerError::StaleGeneration);
            }
            if generation == existing.generation {
                return if digest == existing.descriptor_digest {
                    Ok(false)
                } else {
                    Err(GenerationLedgerError::SameGenerationConflict)
                };
            }
            if existing.state != LedgerInstanceState::Stopped {
                return Err(GenerationLedgerError::PreviousGenerationNotStopped);
            }
        } else if self
            .high_water
            .get(&key)
            .is_some_and(|last| generation <= *last)
        {
            return Err(GenerationLedgerError::StaleGeneration);
        }
        self.append_event(
            "register",
            &key,
            generation,
            &digest,
            Some(LedgerInstanceState::Prepared),
        )?;
        Ok(true)
    }

    pub fn transition(
        &mut self,
        key: &LedgerInstanceKey,
        next: LedgerInstanceState,
    ) -> Result<(), GenerationLedgerError> {
        if self.poisoned {
            return Err(GenerationLedgerError::Poisoned);
        }
        let entry = self
            .current
            .get(key)
            .ok_or(GenerationLedgerError::UnknownInstance)?;
        let allowed = matches!(
            (entry.state, next),
            (LedgerInstanceState::Prepared, LedgerInstanceState::Active)
                | (LedgerInstanceState::Prepared, LedgerInstanceState::Stopped)
                | (LedgerInstanceState::Active, LedgerInstanceState::Stopped)
                | (LedgerInstanceState::Stopped, LedgerInstanceState::Active)
                | (
                    LedgerInstanceState::Stopped,
                    LedgerInstanceState::Quarantined
                )
                | (
                    LedgerInstanceState::Prepared,
                    LedgerInstanceState::Quarantined
                )
                | (
                    LedgerInstanceState::Active,
                    LedgerInstanceState::Quarantined
                )
                | (
                    LedgerInstanceState::Quarantined,
                    LedgerInstanceState::Stopped
                )
        );
        if !allowed {
            return Err(GenerationLedgerError::InvalidTransition);
        }
        let generation = entry.generation;
        let digest = entry.descriptor_digest.clone();
        self.append_event("state", key, generation, &digest, Some(next))
    }

    pub fn unregister(&mut self, key: &LedgerInstanceKey) -> Result<(), GenerationLedgerError> {
        if self.poisoned {
            return Err(GenerationLedgerError::Poisoned);
        }
        let entry = self
            .current
            .get(key)
            .ok_or(GenerationLedgerError::UnknownInstance)?;
        if entry.state != LedgerInstanceState::Stopped {
            return Err(GenerationLedgerError::CannotUnregisterUnlessStopped);
        }
        let generation = entry.generation;
        let digest = entry.descriptor_digest.clone();
        self.append_event("unregister", key, generation, &digest, None)
    }

    pub fn high_water_generation(&self, key: &LedgerInstanceKey) -> Option<u64> {
        self.high_water.get(key).copied()
    }
    pub fn state(&self, key: &LedgerInstanceKey) -> Option<LedgerInstanceState> {
        self.current.get(key).map(|entry| entry.state)
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Test-only helpers for resources that must satisfy the production ledger's
/// private-parent directory requirements. Production validation is unchanged.
#[cfg(test)]
pub(crate) fn test_ledger_path(label: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(1);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before Unix epoch")
        .as_nanos();
    let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
    let safe_label = label
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let directory = std::env::temp_dir().join(format!(
        "avic-ledger-test-{}-{nonce}-{sequence}",
        std::process::id()
    ));
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(windows)]
    let builder = fs::DirBuilder::new();
    builder
        .create(&directory)
        .expect("create private Host ledger test directory");
    directory.join(format!("{safe_label}.jsonl"))
}

#[cfg(test)]
pub(crate) fn remove_test_ledger(path: impl AsRef<Path>) {
    let path = path.as_ref();
    let _ = fs::remove_file(path);
    if let Some(parent) = path.parent() {
        let _ = fs::remove_dir(parent);
    }
}

#[cfg(test)]
pub(crate) fn test_worker_path() -> PathBuf {
    let executable_name = if cfg!(windows) {
        "avic-host-test-worker.exe"
    } else {
        "avic-host-test-worker"
    };
    let cargo_runtime = std::env::var_os("CARGO_BIN_EXE_avic-host-test-worker").map(PathBuf::from);
    let cargo_compile_time = option_env!("CARGO_BIN_EXE_avic-host-test-worker").map(PathBuf::from);
    let configured = std::env::var_os("AVIC_HOST_TEST_WORKER_PATH").map(PathBuf::from);
    let fallback = std::env::current_exe()
        .ok()
        .and_then(|current| current.parent()?.parent().map(Path::to_path_buf))
        .map(|profile_dir| profile_dir.join(executable_name));

    [cargo_runtime, cargo_compile_time, configured, fallback]
        .into_iter()
        .flatten()
        .find(|candidate| candidate.is_absolute() && candidate.is_file())
        .unwrap_or_else(|| {
            panic!("could not resolve real avic-host-test-worker from Cargo, CI, or target profile directory")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp_path(label: &str) -> PathBuf {
        super::test_ledger_path(&format!("ledger-{label}"))
    }
    fn key() -> LedgerInstanceKey {
        LedgerInstanceKey {
            installation_id: "install".into(),
            project_id: "project".into(),
            station_id: "station".into(),
            driver_instance_id: "driver".into(),
        }
    }
    fn digest() -> [u8; 32] {
        Sha256::digest(b"descriptor").into()
    }

    #[test]
    fn durable_register_and_generation_survive_reopen() {
        let path = temp_path("reopen");
        {
            let mut ledger = HostGenerationLedger::open(&path).unwrap();
            assert!(ledger.register(key(), 11, digest()).unwrap());
            assert_eq!(ledger.high_water_generation(&key()), Some(11));
        }
        let ledger = HostGenerationLedger::open(&path).unwrap();
        assert_eq!(ledger.high_water_generation(&key()), Some(11));
        assert_eq!(ledger.state(&key()), Some(LedgerInstanceState::Quarantined));
        drop(ledger);
        super::remove_test_ledger(&path);
    }

    #[test]
    fn exact_replay_is_idempotent_but_conflicting_or_stale_is_rejected() {
        let path = temp_path("replay");
        let mut ledger = HostGenerationLedger::open(&path).unwrap();
        assert!(ledger.register(key(), 4, digest()).unwrap());
        assert!(!ledger.register(key(), 4, digest()).unwrap());
        assert_eq!(
            ledger.register(key(), 4, Sha256::digest(b"other").into()),
            Err(GenerationLedgerError::SameGenerationConflict)
        );
        assert_eq!(
            ledger.register(key(), 3, digest()),
            Err(GenerationLedgerError::StaleGeneration)
        );
        drop(ledger);
        super::remove_test_ledger(&path);
    }

    #[test]
    fn recovered_active_instance_is_quarantined_after_host_restart() {
        let path = temp_path("restart-same-generation");
        {
            let mut ledger = HostGenerationLedger::open(&path).unwrap();
            assert!(ledger.register(key(), 4, digest()).unwrap());
            ledger
                .transition(&key(), LedgerInstanceState::Active)
                .unwrap();
            ledger
                .transition(&key(), LedgerInstanceState::Stopped)
                .unwrap();
            ledger
                .transition(&key(), LedgerInstanceState::Active)
                .unwrap();
            assert_eq!(ledger.state(&key()), Some(LedgerInstanceState::Active));
        }
        {
            let ledger = HostGenerationLedger::open(&path).unwrap();
            assert_eq!(ledger.high_water_generation(&key()), Some(4));
            // An ACTIVE record from a previous Host process is uncertain:
            // replay must fence it into Quarantined until process identity and
            // Runtime binding are independently re-established.
            assert_eq!(ledger.state(&key()), Some(LedgerInstanceState::Quarantined));
        }
        super::remove_test_ledger(&path);
    }

    #[test]
    fn higher_generation_requires_stopped_and_unregister_keeps_tombstone() {
        let path = temp_path("transition");
        let mut ledger = HostGenerationLedger::open(&path).unwrap();
        assert!(ledger.register(key(), 4, digest()).unwrap());
        assert_eq!(
            ledger.register(key(), 5, digest()),
            Err(GenerationLedgerError::PreviousGenerationNotStopped)
        );
        ledger
            .transition(&key(), LedgerInstanceState::Stopped)
            .unwrap();
        assert!(ledger.register(key(), 5, digest()).unwrap());
        ledger
            .transition(&key(), LedgerInstanceState::Stopped)
            .unwrap();
        ledger.unregister(&key()).unwrap();
        assert_eq!(ledger.high_water_generation(&key()), Some(5));
        assert_eq!(
            ledger.register(key(), 5, digest()),
            Err(GenerationLedgerError::StaleGeneration)
        );
        drop(ledger);
        super::remove_test_ledger(&path);
    }

    #[test]
    fn rejects_legacy_unscoped_ledger_version_one() {
        let path = temp_path("legacy-v1");
        fs::write(
            &path,
            b"{\"kind\":\"header\",\"magic\":\"AVIC-HOST-GENERATION-LEDGER\",\"version\":1}\n",
        )
        .unwrap();
        assert!(matches!(
            HostGenerationLedger::open(&path),
            Err(GenerationLedgerError::UnsupportedVersion)
        ));
        super::remove_test_ledger(&path);
    }

    #[test]
    fn project_id_is_part_of_durable_generation_and_replay_scope() {
        let path = temp_path("project-scope");
        let project_a = key();
        let mut project_b = key();
        project_b.project_id = "another-project".into();
        {
            let mut ledger = HostGenerationLedger::open(&path).unwrap();
            assert!(ledger.register(project_a.clone(), 7, digest()).unwrap());
            assert!(ledger.register(project_b.clone(), 7, digest()).unwrap());
            assert_eq!(ledger.high_water_generation(&project_a), Some(7));
            assert_eq!(ledger.high_water_generation(&project_b), Some(7));
            ledger
                .transition(&project_a, LedgerInstanceState::Stopped)
                .unwrap();
            assert_eq!(
                ledger.state(&project_b),
                Some(LedgerInstanceState::Prepared)
            );
        }
        {
            let ledger = HostGenerationLedger::open(&path).unwrap();
            assert_eq!(ledger.high_water_generation(&project_a), Some(7));
            assert_eq!(ledger.high_water_generation(&project_b), Some(7));
            assert_eq!(ledger.state(&project_a), Some(LedgerInstanceState::Stopped));
            assert_eq!(
                ledger.state(&project_b),
                Some(LedgerInstanceState::Quarantined)
            );
        }
        super::remove_test_ledger(&path);
    }

    #[test]
    fn project_identity_has_an_independent_generation_high_water() {
        let path = temp_path("project-scope");
        let mut ledger = HostGenerationLedger::open(&path).unwrap();
        let project_a = key();
        let mut project_b = key();
        project_b.project_id = "project-b".into();
        assert!(ledger.register(project_a.clone(), 9, digest()).unwrap());
        assert!(ledger.register(project_b.clone(), 2, digest()).unwrap());
        assert_eq!(ledger.high_water_generation(&project_a), Some(9));
        assert_eq!(ledger.high_water_generation(&project_b), Some(2));
        drop(ledger);
        let ledger = HostGenerationLedger::open(&path).unwrap();
        assert_eq!(ledger.high_water_generation(&project_a), Some(9));
        assert_eq!(ledger.high_water_generation(&project_b), Some(2));
        drop(ledger);
        super::remove_test_ledger(&path);
    }

    #[test]
    fn complete_record_corruption_fails_closed() {
        let path = temp_path("corrupt");
        {
            let mut ledger = HostGenerationLedger::open(&path).unwrap();
            ledger.register(key(), 1, digest()).unwrap();
        }
        let mut bytes = fs::read(&path).unwrap();
        let index = bytes.iter().position(|b| *b == b'\n').unwrap() + 1;
        // Inject an invalid UTF-8 byte so the record is unambiguously
        // corrupt regardless of the serialized JSON container shape.
        bytes[index] = 0xff;
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            HostGenerationLedger::open(&path),
            Err(GenerationLedgerError::CorruptRecord)
        ));
        super::remove_test_ledger(&path);
    }

    #[test]
    fn unterminated_final_record_is_truncated_then_recovered() {
        let path = temp_path("torn");
        {
            let mut ledger = HostGenerationLedger::open(&path).unwrap();
            ledger.register(key(), 1, digest()).unwrap();
        }
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{partial");
        fs::write(&path, &bytes).unwrap();
        let ledger = HostGenerationLedger::open(&path).unwrap();
        assert_eq!(ledger.high_water_generation(&key()), Some(1));
        drop(ledger);
        super::remove_test_ledger(&path);
    }

    #[test]
    fn exclusive_lock_prevents_two_writers() {
        let path = temp_path("lock");
        let first = HostGenerationLedger::open(&path).unwrap();
        assert!(matches!(
            HostGenerationLedger::open(&path),
            Err(GenerationLedgerError::LockUnavailable)
        ));
        drop(first);
        super::remove_test_ledger(&path);
    }
}
