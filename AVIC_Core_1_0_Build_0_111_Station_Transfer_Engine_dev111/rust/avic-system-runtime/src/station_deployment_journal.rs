//! Durable, single-writer Station deployment transaction journal.
//!
//! Every Stage/Activate/Confirm/Rollback transition is appended and synced
//! before it is acknowledged. A restart replays the exact signed envelope and
//! leaves an unconfirmed activation unconfirmed; it never auto-confirms it.
use crate::station_deployment_envelope::{
    SignedStationDeploymentEnvelope, StationDeploymentLedger, StationDeploymentRecord,
    StationDeploymentTransitionError,
};
use crate::station_transfer_preflight::{
    evaluate_station_transfer_preflight, StationTransferPreflightReport, StationTransferTarget,
};
use ed25519_dalek::VerifyingKey;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: &str = "AVIC-STATION-DEPLOYMENT-JOURNAL";
const VERSION: u64 = 1;
const MAX_JOURNAL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 68 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalHeader {
    kind: String,
    magic: String,
    version: u64,
    checksum: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum JournalOperation {
    Stage {
        signed_envelope: Box<SignedStationDeploymentEnvelope>,
    },
    Activate,
    Confirm,
    Rollback,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalRecord {
    sequence: u64,
    operation: JournalOperation,
    checksum: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationDeploymentJournalError {
    Io {
        operation: &'static str,
        kind: io::ErrorKind,
    },
    LockUnavailable,
    NotRegularFile,
    JournalTooLarge,
    RecordTooLarge,
    CorruptRecord,
    UnsupportedVersion,
    SequenceExhausted,
    Poisoned,
    Transition(StationDeploymentTransitionError),
    PreflightRequirementsMissing,
    PreflightBlocked(Vec<String>),
}

impl std::fmt::Display for StationDeploymentJournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Station deployment journal error: {self:?}")
    }
}
impl std::error::Error for StationDeploymentJournalError {}

impl From<StationDeploymentTransitionError> for StationDeploymentJournalError {
    fn from(value: StationDeploymentTransitionError) -> Self {
        Self::Transition(value)
    }
}

fn ioerr(operation: &'static str, error: io::Error) -> StationDeploymentJournalError {
    StationDeploymentJournalError::Io {
        operation,
        kind: error.kind(),
    }
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn checksum<T: Serialize>(value: &T) -> Result<String, StationDeploymentJournalError> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| StationDeploymentJournalError::CorruptRecord)?;
    Ok(hex(&Sha256::digest(bytes)))
}

fn open_file(path: &Path) -> Result<File, StationDeploymentJournalError> {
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
    options.open(path).map_err(|e| ioerr("open", e))
}

fn sync_parent(path: &Path) -> Result<(), StationDeploymentJournalError> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| ioerr("sync_parent", e))?;
    }
    #[cfg(windows)]
    {
        // File contents are flushed on every append. Directory-entry power-loss
        // guarantees vary by Windows filesystem and remain a platform acceptance test.
        let _ = path;
    }
    Ok(())
}

pub struct StationDeploymentJournalStore {
    path: PathBuf,
    file: File,
    sequence: u64,
    ledger: StationDeploymentLedger,
    trusted_keys: BTreeMap<String, VerifyingKey>,
    installation_id: String,
    project_id: String,
    station_id: String,
    poisoned: bool,
}

impl StationDeploymentJournalStore {
    pub fn open(
        path: impl AsRef<Path>,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        trusted_keys: BTreeMap<String, VerifyingKey>,
    ) -> Result<Self, StationDeploymentJournalError> {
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
        let file = open_file(&path)?;
        let metadata = file.metadata().map_err(|e| ioerr("metadata", e))?;
        if !metadata.is_file() {
            return Err(StationDeploymentJournalError::NotRegularFile);
        }
        FileExt::try_lock_exclusive(&file)
            .map_err(|_| StationDeploymentJournalError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| ioerr("secure_file", e))?;
        }

        let mut store = Self {
            path,
            file,
            sequence: 0,
            ledger: StationDeploymentLedger::default(),
            trusted_keys,
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            poisoned: false,
        };
        let length = store
            .file
            .metadata()
            .map_err(|e| ioerr("metadata_locked", e))?
            .len();
        if length > MAX_JOURNAL_BYTES {
            return Err(StationDeploymentJournalError::JournalTooLarge);
        }
        if length == 0 {
            store.append_header()?;
            sync_parent(&store.path)?;
            return Ok(store);
        }

        let mut bytes = Vec::with_capacity(length as usize);
        store
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|e| ioerr("seek_recovery", e))?;
        store
            .file
            .read_to_end(&mut bytes)
            .map_err(|e| ioerr("read_recovery", e))?;
        if !bytes.ends_with(b"\n") {
            let valid = bytes
                .iter()
                .rposition(|b| *b == b'\n')
                .map(|index| index + 1)
                .unwrap_or(0);
            store
                .file
                .set_len(valid as u64)
                .map_err(|e| ioerr("truncate_torn_tail", e))?;
            store
                .file
                .sync_all()
                .map_err(|e| ioerr("sync_torn_tail", e))?;
            bytes.truncate(valid);
        }
        let mut lines = bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty());
        let header_line = lines
            .next()
            .ok_or(StationDeploymentJournalError::CorruptRecord)?;
        let header: JournalHeader = serde_json::from_slice(header_line)
            .map_err(|_| StationDeploymentJournalError::CorruptRecord)?;
        let header_payload = (header.kind.as_str(), header.magic.as_str(), header.version);
        if header.kind != "header" || header.magic != MAGIC {
            return Err(StationDeploymentJournalError::CorruptRecord);
        }
        if header.version != VERSION {
            return Err(StationDeploymentJournalError::UnsupportedVersion);
        }
        if checksum(&header_payload)? != header.checksum {
            return Err(StationDeploymentJournalError::CorruptRecord);
        }

        for line in lines {
            if line.len() > MAX_RECORD_BYTES {
                return Err(StationDeploymentJournalError::RecordTooLarge);
            }
            let record: JournalRecord = serde_json::from_slice(line)
                .map_err(|_| StationDeploymentJournalError::CorruptRecord)?;
            if store.sequence.checked_add(1) != Some(record.sequence) {
                return Err(StationDeploymentJournalError::CorruptRecord);
            }
            let expected = checksum(&(record.sequence, &record.operation))?;
            if expected != record.checksum {
                return Err(StationDeploymentJournalError::CorruptRecord);
            }
            store.apply_operation(record.operation)?;
            store.sequence = record.sequence;
        }
        store
            .file
            .seek(SeekFrom::End(0))
            .map_err(|e| ioerr("seek_append", e))?;
        sync_parent(&store.path)?;
        Ok(store)
    }

    fn append_header(&mut self) -> Result<(), StationDeploymentJournalError> {
        let payload = ("header", MAGIC, VERSION);
        let header = JournalHeader {
            kind: "header".into(),
            magic: MAGIC.into(),
            version: VERSION,
            checksum: checksum(&payload)?,
        };
        let mut bytes = serde_json::to_vec(&header)
            .map_err(|_| StationDeploymentJournalError::CorruptRecord)?;
        bytes.push(b'\n');
        self.file
            .write_all(&bytes)
            .and_then(|_| self.file.sync_all())
            .map_err(|e| ioerr("write_header", e))
    }

    fn apply_operation(
        &mut self,
        operation: JournalOperation,
    ) -> Result<(), StationDeploymentJournalError> {
        match operation {
            JournalOperation::Stage { signed_envelope } => {
                self.ledger.stage(
                    &signed_envelope,
                    &self.trusted_keys,
                    &self.installation_id,
                    &self.project_id,
                    &self.station_id,
                )?;
            }
            JournalOperation::Activate => {
                self.ledger.activate()?;
            }
            JournalOperation::Confirm => {
                self.ledger.confirm()?;
            }
            JournalOperation::Rollback => {
                self.ledger.rollback()?;
            }
        }
        Ok(())
    }

    fn commit(&mut self, operation: JournalOperation) -> Result<(), StationDeploymentJournalError> {
        if self.poisoned {
            return Err(StationDeploymentJournalError::Poisoned);
        }
        // Validate on a cloned state before writing. The durable event is then
        // replayed into the live state only after write_all + sync_all succeed.
        let mut candidate = self.ledger.clone();
        apply_to_ledger(
            &mut candidate,
            &operation,
            &self.trusted_keys,
            &self.installation_id,
            &self.project_id,
            &self.station_id,
        )?;
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(StationDeploymentJournalError::SequenceExhausted)?;
        let digest = checksum(&(sequence, &operation))?;
        let record = JournalRecord {
            sequence,
            operation: operation.clone(),
            checksum: digest,
        };
        let mut bytes = serde_json::to_vec(&record)
            .map_err(|_| StationDeploymentJournalError::CorruptRecord)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(StationDeploymentJournalError::RecordTooLarge);
        }
        bytes.push(b'\n');
        let current = self
            .file
            .metadata()
            .map_err(|e| ioerr("metadata_before_append", e))?
            .len();
        if current.saturating_add(bytes.len() as u64) > MAX_JOURNAL_BYTES {
            return Err(StationDeploymentJournalError::JournalTooLarge);
        }
        if let Err(error) = self
            .file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|_| self.file.sync_all())
        {
            self.poisoned = true;
            return Err(ioerr("append_sync", error));
        }
        self.ledger = candidate;
        self.sequence = sequence;
        Ok(())
    }

    /// Mandatory in-crate target-side compatibility gate. This is deliberately
    /// not a public crate API: an HTTP/Workbench caller must never supply target
    /// capabilities. The future Supervisor composition root must obtain these
    /// facts from its authenticated platform/Worker inventory before calling.
    #[allow(
        dead_code,
        reason = "reserved for the authenticated Supervisor deployment composition root"
    )]
    pub(crate) fn stage_after_preflight(
        &mut self,
        signed: SignedStationDeploymentEnvelope,
        target: &StationTransferTarget,
    ) -> Result<StationDeploymentRecord, StationDeploymentJournalError> {
        signed.verify(&self.trusted_keys).map_err(|error| {
            StationDeploymentJournalError::Transition(StationDeploymentTransitionError::Signature(
                error,
            ))
        })?;
        let requirements = signed
            .envelope
            .payload
            .transfer_requirements
            .as_ref()
            .ok_or(StationDeploymentJournalError::PreflightRequirementsMissing)?;
        if requirements.station_id != self.station_id {
            return Err(StationDeploymentJournalError::PreflightBlocked(vec![
                "station_id_mismatch".to_owned(),
            ]));
        }
        let report: StationTransferPreflightReport =
            evaluate_station_transfer_preflight(requirements, target);
        let blockers: Vec<String> = report
            .blockers()
            .map(|finding| finding.code.to_owned())
            .collect();
        if !report.is_compatible() {
            return Err(StationDeploymentJournalError::PreflightBlocked(blockers));
        }
        self.commit(JournalOperation::Stage {
            signed_envelope: Box::new(signed),
        })?;
        self.ledger
            .staged()
            .cloned()
            .ok_or(StationDeploymentJournalError::CorruptRecord)
    }

    #[cfg(test)]
    fn stage(
        &mut self,
        signed: SignedStationDeploymentEnvelope,
    ) -> Result<StationDeploymentRecord, StationDeploymentJournalError> {
        self.commit(JournalOperation::Stage {
            signed_envelope: Box::new(signed),
        })?;
        self.ledger
            .staged()
            .cloned()
            .ok_or(StationDeploymentJournalError::CorruptRecord)
    }

    pub fn activate(&mut self) -> Result<StationDeploymentRecord, StationDeploymentJournalError> {
        self.commit(JournalOperation::Activate)?;
        self.ledger
            .active()
            .cloned()
            .ok_or(StationDeploymentJournalError::CorruptRecord)
    }

    pub fn confirm(&mut self) -> Result<StationDeploymentRecord, StationDeploymentJournalError> {
        self.commit(JournalOperation::Confirm)?;
        self.ledger
            .active()
            .cloned()
            .ok_or(StationDeploymentJournalError::CorruptRecord)
    }

    pub fn rollback(&mut self) -> Result<StationDeploymentRecord, StationDeploymentJournalError> {
        self.commit(JournalOperation::Rollback)?;
        self.ledger
            .active()
            .cloned()
            .ok_or(StationDeploymentJournalError::CorruptRecord)
    }

    pub fn active(&self) -> Option<&StationDeploymentRecord> {
        self.ledger.active()
    }
    pub fn staged(&self) -> Option<&StationDeploymentRecord> {
        self.ledger.staged()
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn highest_seen_generation(&self) -> u64 {
        self.ledger.highest_seen_generation()
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn apply_to_ledger(
    ledger: &mut StationDeploymentLedger,
    operation: &JournalOperation,
    trusted_keys: &BTreeMap<String, VerifyingKey>,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
) -> Result<(), StationDeploymentJournalError> {
    match operation {
        JournalOperation::Stage { signed_envelope } => {
            ledger.stage(
                signed_envelope,
                trusted_keys,
                installation_id,
                project_id,
                station_id,
            )?;
        }
        JournalOperation::Activate => {
            ledger.activate()?;
        }
        JournalOperation::Confirm => {
            ledger.confirm()?;
        }
        JournalOperation::Rollback => {
            ledger.rollback()?;
        }
    }
    Ok(())
}

impl Drop for StationDeploymentJournalStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station_deployment_envelope::signature_tests::fixture_signed_envelope;
    use crate::station_deployment_envelope::StationDeploymentPhase;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(1);

    fn path(label: &str) -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "avic-station-deployment-journal-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{label}.jsonl"))
    }

    fn open(path: &Path, keys: BTreeMap<String, VerifyingKey>) -> StationDeploymentJournalStore {
        StationDeploymentJournalStore::open(path, "install-a", "project-a", "station-a", keys)
            .unwrap()
    }

    #[test]
    fn stage_activate_and_confirm_survive_restart_with_signed_envelope() {
        let path = path("confirmed");
        let (signed, keys) = fixture_signed_envelope();
        {
            let mut store = open(&path, keys.clone());
            assert_eq!(
                store.stage(signed).unwrap().phase,
                StationDeploymentPhase::Staged
            );
            assert_eq!(
                store.activate().unwrap().phase,
                StationDeploymentPhase::Activated
            );
            assert_eq!(
                store.confirm().unwrap().phase,
                StationDeploymentPhase::Confirmed
            );
            assert_eq!(store.sequence(), 3);
        }
        let store = open(&path, keys);
        assert_eq!(
            store.active().unwrap().phase,
            StationDeploymentPhase::Confirmed
        );
        assert_eq!(store.active().unwrap().generation, 12);
        drop(store);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn unconfirmed_activation_is_not_auto_confirmed_after_restart() {
        let path = path("unconfirmed");
        let (signed, keys) = fixture_signed_envelope();
        {
            let mut store = open(&path, keys.clone());
            store.stage(signed).unwrap();
            store.activate().unwrap();
        }
        let mut store = open(&path, keys);
        assert_eq!(
            store.active().unwrap().phase,
            StationDeploymentPhase::Activated
        );
        assert_eq!(
            store.stage(fixture_signed_envelope().0),
            Err(StationDeploymentJournalError::Transition(
                StationDeploymentTransitionError::InvalidTransition
            ))
        );
        drop(store);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn exclusive_writer_lock_and_torn_tail_recovery() {
        let path = path("torn");
        let (_signed, keys) = fixture_signed_envelope();
        let first = open(&path, keys.clone());
        assert!(matches!(
            StationDeploymentJournalStore::open(
                &path,
                "install-a",
                "project-a",
                "station-a",
                keys.clone()
            ),
            Err(StationDeploymentJournalError::LockUnavailable)
        ));
        drop(first);
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{partial");
        fs::write(&path, bytes).unwrap();
        let store = open(&path, keys);
        assert_eq!(store.sequence(), 0);
        drop(store);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn rejects_complete_record_checksum_corruption() {
        let path = path("corrupt");
        let (signed, keys) = fixture_signed_envelope();
        {
            let mut store = open(&path, keys.clone());
            store.stage(signed).unwrap();
        }
        let mut bytes = fs::read(&path).unwrap();
        let index = bytes.iter().position(|byte| *byte == b'\n').unwrap() + 2;
        bytes[index] = if bytes[index] == b'{' { b'[' } else { b'{' };
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            StationDeploymentJournalStore::open(&path, "install-a", "project-a", "station-a", keys),
            Err(StationDeploymentJournalError::CorruptRecord)
        ));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
