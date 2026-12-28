//! Durable, Station-scoped BACnet Trend Log archive.
//!
//! The archive is separate from the Worker ingress WAL: it stores decoded
//! BACnet LogRecord values and their source identity, not transport frames.

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
#[cfg(not(windows))]
use std::fs::{self, OpenOptions};
use std::io;
use std::io::Write;
#[cfg(not(windows))]
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const HISTORY_ARCHIVE_MAX_RECORD_BYTES: usize = 256 * 1024;
pub const HISTORY_ARCHIVE_MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub const HISTORY_ARCHIVE_MAX_RECORDS: usize = 2_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryArchiveRecord {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub driver_id: String,
    pub runtime_generation: u64,
    pub device_instance: u32,
    pub object_type: u32,
    pub object_instance: u32,
    pub sequence: u32,
    pub datum_tag: u8,
    pub status_flags: u32,
    pub timestamp: serde_json::Value,
    pub value: serde_json::Value,
}

impl HistoryArchiveRecord {
    pub fn validate(&self) -> Result<(), HistoryArchiveError> {
        for (name, value) in [
            ("project_id", self.project_id.as_str()),
            ("application_id", self.application_id.as_str()),
            ("station_id", self.station_id.as_str()),
            ("driver_id", self.driver_id.as_str()),
        ] {
            if value.is_empty()
                || value.len() > 128
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
            {
                return Err(HistoryArchiveError::InvalidIdentity(name));
            }
        }
        if self.runtime_generation == 0
            || self.device_instance > 4_194_303
            || !matches!(self.object_type, 20 | 25 | 27)
            || self.object_instance > 4_194_302
            || self.sequence == 0
            || self.datum_tag > 10
        {
            return Err(HistoryArchiveError::InvalidRecord);
        }
        let timestamp = self
            .timestamp
            .as_object()
            .ok_or(HistoryArchiveError::InvalidTimestamp)?;
        for key in [
            "year",
            "month",
            "day",
            "weekday",
            "hour",
            "minute",
            "second",
            "hundredths",
        ] {
            if !timestamp.get(key).is_some_and(serde_json::Value::is_u64) {
                return Err(HistoryArchiveError::InvalidTimestamp);
            }
        }
        let within_or_wildcard = |key: &str, minimum: u64, maximum: u64| {
            timestamp
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|value| value == 255 || (minimum..=maximum).contains(&value))
        };
        if !within_or_wildcard("year", 1900, 2155)
            || !within_or_wildcard("month", 1, 12)
            || !within_or_wildcard("day", 1, 31)
            || !within_or_wildcard("weekday", 1, 7)
            || !within_or_wildcard("hour", 0, 23)
            || !within_or_wildcard("minute", 0, 59)
            || !within_or_wildcard("second", 0, 59)
            || !within_or_wildcard("hundredths", 0, 99)
        {
            return Err(HistoryArchiveError::InvalidTimestamp);
        }
        let encoded = serde_json::to_vec(self).map_err(|_| HistoryArchiveError::Encoding)?;
        if encoded.len() > HISTORY_ARCHIVE_MAX_RECORD_BYTES {
            return Err(HistoryArchiveError::RecordTooLarge);
        }
        Ok(())
    }

    fn key(&self) -> HistoryArchiveKey {
        HistoryArchiveKey {
            device_instance: self.device_instance,
            object_type: self.object_type,
            object_instance: self.object_instance,
            sequence: self.sequence,
            timestamp: self.timestamp.to_string(),
        }
    }
}

fn same_history_sample(existing: &HistoryArchiveRecord, incoming: &HistoryArchiveRecord) -> bool {
    if existing == incoming {
        return true;
    }
    // Runtime generation is provenance, not physical sample identity. A
    // Station restart must not duplicate the same retained TrendLog sample.
    let mut comparable = incoming.clone();
    comparable.runtime_generation = existing.runtime_generation;
    existing == &comparable
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct HistoryArchiveKey {
    device_instance: u32,
    object_type: u32,
    object_instance: u32,
    sequence: u32,
    timestamp: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryArchiveError {
    InvalidIdentity(&'static str),
    InvalidRecord,
    InvalidTimestamp,
    Encoding,
    RecordTooLarge,
    FileTooLarge,
    RecordLimitExceeded,
    CorruptRecord { line: usize },
    ConflictingDuplicate { sequence: u32 },
    ArchiveIdentityMismatch,
    Busy,
    Security(&'static str),
    Io(String),
}

impl std::fmt::Display for HistoryArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Station History archive error: {self:?}")
    }
}
impl std::error::Error for HistoryArchiveError {}

impl From<io::Error> for HistoryArchiveError {
    fn from(value: io::Error) -> Self {
        Self::Io(value.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryArchiveRecovery {
    pub record_count: usize,
    pub truncated_incomplete_tail: bool,
    pub file_bytes: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveEnvelope {
    record: HistoryArchiveRecord,
    sha256: String,
}

fn digest(record: &HistoryArchiveRecord) -> Result<String, HistoryArchiveError> {
    let bytes = serde_json::to_vec(record).map_err(|_| HistoryArchiveError::Encoding)?;
    let hash = Sha256::digest(bytes);
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn encode_line(record: &HistoryArchiveRecord) -> Result<Vec<u8>, HistoryArchiveError> {
    record.validate()?;
    let envelope = ArchiveEnvelope {
        record: record.clone(),
        sha256: digest(record)?,
    };
    let mut bytes = serde_json::to_vec(&envelope).map_err(|_| HistoryArchiveError::Encoding)?;
    if bytes.len() > HISTORY_ARCHIVE_MAX_RECORD_BYTES {
        return Err(HistoryArchiveError::RecordTooLarge);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(not(windows))]
fn decode_line(
    line: &[u8],
    line_number: usize,
) -> Result<HistoryArchiveRecord, HistoryArchiveError> {
    if line.len() > HISTORY_ARCHIVE_MAX_RECORD_BYTES {
        return Err(HistoryArchiveError::RecordTooLarge);
    }
    let envelope: ArchiveEnvelope = serde_json::from_slice(line)
        .map_err(|_| HistoryArchiveError::CorruptRecord { line: line_number })?;
    envelope.record.validate()?;
    if digest(&envelope.record)? != envelope.sha256 {
        return Err(HistoryArchiveError::CorruptRecord { line: line_number });
    }
    Ok(envelope.record)
}

/// Single-writer append-only archive for one Project/Application/Station/Driver.
pub struct HistoryArchiveFileStore {
    path: PathBuf,
    file: File,
    identity: (String, String, String, String),
    records: BTreeMap<HistoryArchiveKey, HistoryArchiveRecord>,
    ordered_records: Vec<HistoryArchiveRecord>,
    file_bytes: u64,
    poisoned: bool,
}

impl std::fmt::Debug for HistoryArchiveFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryArchiveFileStore")
            .field("path", &self.path)
            .field("record_count", &self.records.len())
            .field("file_bytes", &self.file_bytes)
            .finish()
    }
}

impl Drop for HistoryArchiveFileStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

impl HistoryArchiveFileStore {
    pub fn open(
        path: impl AsRef<Path>,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        driver_id: &str,
    ) -> Result<(Self, HistoryArchiveRecovery), HistoryArchiveError> {
        #[cfg(windows)]
        {
            let _ = (path, project_id, application_id, station_id, driver_id);
            Err(HistoryArchiveError::Security(
                "Windows History archive is disabled until trusted Host identity and handle-based ACL verification are enforced",
            ))
        }
        #[cfg(not(windows))]
        {
            let identity = (
                project_id.to_owned(),
                application_id.to_owned(),
                station_id.to_owned(),
                driver_id.to_owned(),
            );
            let probe = HistoryArchiveRecord {
                project_id: identity.0.clone(),
                application_id: identity.1.clone(),
                station_id: identity.2.clone(),
                driver_id: identity.3.clone(),
                runtime_generation: 1,
                device_instance: 0,
                object_type: 20,
                object_instance: 0,
                sequence: 1,
                datum_tag: 0,
                status_flags: 0,
                timestamp: serde_json::json!({
                    "year": 2000, "month": 1, "day": 1, "weekday": 6,
                    "hour": 0, "minute": 0, "second": 0, "hundredths": 0
                }),
                value: serde_json::Value::Null,
            };
            probe.validate()?;

            let path = path.as_ref().to_path_buf();
            let parent = path
                .parent()
                .ok_or(HistoryArchiveError::Security("archive path has no parent"))?;
            if !parent.exists() {
                let mut builder = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder.create(parent)?;
            }
            let parent_meta = fs::symlink_metadata(parent)?;
            if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
                return Err(HistoryArchiveError::Security(
                    "archive parent must be a real directory",
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if parent_meta.uid() != unsafe { libc::geteuid() }
                    || parent_meta.mode() & 0o077 != 0
                {
                    return Err(HistoryArchiveError::Security(
                        "archive directory must be service-owned mode 0700 or stricter",
                    ));
                }
            }
            if let Ok(meta) = fs::symlink_metadata(&path) {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(HistoryArchiveError::Security(
                        "archive must be a regular file",
                    ));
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
            let mut file = options.open(&path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                if file.metadata()?.file_type().is_symlink() {
                    return Err(HistoryArchiveError::Security(
                        "archive must not be a symlink",
                    ));
                }
                let metadata = file.metadata()?;
                if !metadata.is_file()
                    || metadata.uid() != unsafe { libc::geteuid() }
                    || metadata.permissions().mode() & 0o077 != 0
                {
                    return Err(HistoryArchiveError::Security(
                        "archive permissions must be 0600",
                    ));
                }
            }
            File::open(parent)?.sync_all()?;
            file.try_lock_exclusive().map_err(|error| {
                if error.kind() == io::ErrorKind::WouldBlock {
                    HistoryArchiveError::Busy
                } else {
                    HistoryArchiveError::Io(error.to_string())
                }
            })?;

            let length = file.metadata()?.len();
            if length > HISTORY_ARCHIVE_MAX_FILE_BYTES {
                return Err(HistoryArchiveError::FileTooLarge);
            }
            let mut bytes = Vec::with_capacity(length as usize);
            file.seek(SeekFrom::Start(0))?;
            file.read_to_end(&mut bytes)?;
            let mut records = BTreeMap::new();
            let mut ordered_records = Vec::new();
            let mut valid_len = 0usize;
            let mut incomplete = false;
            let mut line_number = 0usize;
            let mut start = 0usize;
            while start < bytes.len() {
                let Some(relative_end) = bytes[start..].iter().position(|byte| *byte == b'\n')
                else {
                    incomplete = true;
                    break;
                };
                let end = start + relative_end;
                line_number += 1;
                let record = decode_line(&bytes[start..end], line_number)?;
                if (
                    record.project_id.as_str(),
                    record.application_id.as_str(),
                    record.station_id.as_str(),
                    record.driver_id.as_str(),
                ) != (
                    identity.0.as_str(),
                    identity.1.as_str(),
                    identity.2.as_str(),
                    identity.3.as_str(),
                ) {
                    return Err(HistoryArchiveError::ArchiveIdentityMismatch);
                }
                let key = record.key();
                match records.get(&key) {
                    Some(existing) if same_history_sample(existing, &record) => {
                        // Older archive versions included runtime_generation in
                        // the key. Collapse an identical replay during recovery.
                    }
                    Some(_) => {
                        return Err(HistoryArchiveError::CorruptRecord { line: line_number });
                    }
                    None => {
                        records.insert(key, record.clone());
                        ordered_records.push(record);
                    }
                }
                if records.len() > HISTORY_ARCHIVE_MAX_RECORDS {
                    return Err(HistoryArchiveError::RecordLimitExceeded);
                }
                valid_len = end + 1;
                start = end + 1;
            }
            if incomplete {
                file.set_len(valid_len as u64)?;
                file.sync_all()?;
            }
            file.seek(SeekFrom::End(0))?;
            let file_bytes = file.metadata()?.len();
            let recovery = HistoryArchiveRecovery {
                record_count: records.len(),
                truncated_incomplete_tail: incomplete,
                file_bytes,
            };
            Ok((
                Self {
                    path,
                    file,
                    identity,
                    records,
                    ordered_records,
                    file_bytes,
                    poisoned: false,
                },
                recovery,
            ))
        }
    }

    /// Appends a decoded Trend Log page. Identical replayed sequences are
    /// idempotent; a sequence reused with different content fails closed.
    pub fn append_page(
        &mut self,
        records: &[HistoryArchiveRecord],
    ) -> Result<usize, HistoryArchiveError> {
        if self.poisoned {
            return Err(HistoryArchiveError::Security(
                "archive handle is poisoned; reopen and recover",
            ));
        }
        if records.is_empty() {
            return Ok(0);
        }
        let mut pending = BTreeMap::new();
        let mut pending_order = Vec::new();
        for record in records {
            record.validate()?;
            if (
                record.project_id.as_str(),
                record.application_id.as_str(),
                record.station_id.as_str(),
                record.driver_id.as_str(),
            ) != (
                self.identity.0.as_str(),
                self.identity.1.as_str(),
                self.identity.2.as_str(),
                self.identity.3.as_str(),
            ) {
                return Err(HistoryArchiveError::ArchiveIdentityMismatch);
            }
            let key = record.key();
            match self.records.get(&key) {
                Some(existing) if same_history_sample(existing, record) => continue,
                Some(_) => {
                    return Err(HistoryArchiveError::ConflictingDuplicate {
                        sequence: record.sequence,
                    });
                }
                None => {}
            }
            match pending.get(&key) {
                Some(existing) if same_history_sample(existing, record) => continue,
                Some(_) => {
                    return Err(HistoryArchiveError::ConflictingDuplicate {
                        sequence: record.sequence,
                    });
                }
                None => {
                    pending.insert(key.clone(), record.clone());
                    pending_order.push(key);
                }
            }
        }
        if self.records.len().saturating_add(pending.len()) > HISTORY_ARCHIVE_MAX_RECORDS {
            return Err(HistoryArchiveError::RecordLimitExceeded);
        }
        let mut encoded = Vec::new();
        for key in &pending_order {
            if let Some(record) = pending.get(key) {
                encoded.extend_from_slice(&encode_line(record)?);
            }
        }
        let next_len = self
            .file_bytes
            .checked_add(encoded.len() as u64)
            .ok_or(HistoryArchiveError::FileTooLarge)?;
        if next_len > HISTORY_ARCHIVE_MAX_FILE_BYTES {
            return Err(HistoryArchiveError::FileTooLarge);
        }
        let appended_count = pending.len();
        if !encoded.is_empty() {
            if let Err(error) = self
                .file
                .write_all(&encoded)
                .and_then(|_| self.file.sync_all())
            {
                self.poisoned = true;
                return Err(HistoryArchiveError::Io(error.to_string()));
            }
            self.file_bytes = next_len;
            for key in pending_order {
                if let Some(record) = pending.remove(&key) {
                    self.records.insert(key, record.clone());
                    self.ordered_records.push(record);
                }
            }
        }
        Ok(appended_count)
    }

    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    pub fn file_bytes(&self) -> u64 {
        self.file_bytes
    }

    pub fn read_records(&self, limit: usize) -> Vec<HistoryArchiveRecord> {
        self.ordered_records
            .iter()
            .rev()
            .take(limit.min(10_000))
            .cloned()
            .collect()
    }

    /// Reads one TrendLog object in append order. The cursor is the stable,
    /// one-based archive order, not the BACnet sequence (which can wrap).
    pub fn read_records_for_object(
        &self,
        device_instance: u32,
        object_type: u32,
        object_instance: u32,
        before_order: Option<u64>,
        limit: usize,
    ) -> Vec<(u64, HistoryArchiveRecord)> {
        self.ordered_records
            .iter()
            .enumerate()
            .rev()
            .filter(|(index, record)| {
                record.device_instance == device_instance
                    && record.object_type == object_type
                    && record.object_instance == object_instance
                    && before_order.is_none_or(|cursor| (*index as u64 + 1) < cursor)
            })
            .take(limit.clamp(1, 10_000))
            .map(|(index, record)| (index as u64 + 1, record.clone()))
            .collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn path(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "avic-history-{label}-{}-{nonce}",
            std::process::id()
        ));
        let mut builder = fs::DirBuilder::new();
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700).create(&directory).unwrap();
        directory.join("archive.jsonl")
    }

    fn record(sequence: u32, value: i64) -> HistoryArchiveRecord {
        HistoryArchiveRecord {
            project_id: "project-a".into(),
            application_id: "application-a".into(),
            station_id: "station-a".into(),
            driver_id: "driver-bacnet".into(),
            runtime_generation: 9,
            device_instance: 123,
            object_type: 20,
            object_instance: 7,
            sequence,
            datum_tag: 3,
            status_flags: 0,
            timestamp: serde_json::json!({
                "year": 2026, "month": 12, "day": 15, "weekday": 2,
                "hour": 12, "minute": 30, "second": 0, "hundredths": 0
            }),
            value: serde_json::json!(value),
        }
    }

    #[test]
    fn archive_appends_recovers_and_replays_idempotently() {
        let path = path("recovery");
        let (mut store, recovery) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        assert_eq!(recovery.record_count, 0);
        assert_eq!(
            store.append_page(&[record(1, 42), record(2, 43)]).unwrap(),
            2
        );
        assert_eq!(store.append_page(&[record(1, 42)]).unwrap(), 0);
        assert_eq!(store.record_count(), 2);
        drop(store);
        let (store, recovery) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        assert_eq!(recovery.record_count, 2);
        assert_eq!(store.read_records(10).len(), 2);
        let page = store.read_records_for_object(123, 20, 7, None, 1);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].1.sequence, 2);
        let next = store.read_records_for_object(123, 20, 7, Some(page[0].0), 10);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].1.sequence, 1);
        drop(store);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn archive_pagination_preserves_sequence_wrap_append_order() {
        let path = path("sequence-wrap");
        let (mut store, _) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        store
            .append_page(&[record(u32::MAX, 1), record(1, 2), record(2, 3)])
            .unwrap();
        let first = store.read_records_for_object(123, 20, 7, None, 1);
        assert_eq!(first[0].1.sequence, 2);
        let second = store.read_records_for_object(123, 20, 7, Some(first[0].0), 1);
        assert_eq!(second[0].1.sequence, 1);
        let third = store.read_records_for_object(123, 20, 7, Some(second[0].0), 1);
        assert_eq!(third[0].1.sequence, u32::MAX);
        drop(store);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn archive_replay_is_idempotent_across_runtime_generations() {
        let path = path("generation-replay");
        let (mut store, _) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        let original = record(17, 42);
        assert_eq!(
            store.append_page(std::slice::from_ref(&original)).unwrap(),
            1
        );

        let mut replay_after_restart = original.clone();
        replay_after_restart.runtime_generation = 10;
        assert_eq!(store.append_page(&[replay_after_restart]).unwrap(), 0);
        assert_eq!(store.record_count(), 1);
        assert_eq!(store.read_records(1)[0].runtime_generation, 9);

        let mut conflicting_replay = original.clone();
        conflicting_replay.runtime_generation = 10;
        conflicting_replay.value = serde_json::json!(99);
        assert_eq!(
            store.append_page(&[conflicting_replay]),
            Err(HistoryArchiveError::ConflictingDuplicate { sequence: 17 })
        );

        let mut wrapped_sequence_sample = original;
        wrapped_sequence_sample.timestamp["second"] = serde_json::json!(1);
        wrapped_sequence_sample.runtime_generation = 10;
        assert_eq!(store.append_page(&[wrapped_sequence_sample]).unwrap(), 1);
        assert_eq!(store.record_count(), 2);

        drop(store);
        let (store, recovery) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        assert_eq!(recovery.record_count, 2);
        assert_eq!(store.record_count(), 2);
        drop(store);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn archive_page_validation_is_atomic_before_durable_append() {
        let path = path("atomic-page");
        let (mut store, _) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        store.append_page(&[record(7, 42)]).unwrap();
        let before_bytes = store.file_bytes();

        // The first item is new, but the second conflicts with an existing
        // physical sample. The entire page must be rejected before any bytes
        // are appended; otherwise a failed import could leave a partial page.
        let result = store.append_page(&[record(8, 43), record(7, 99)]);
        assert_eq!(
            result,
            Err(HistoryArchiveError::ConflictingDuplicate { sequence: 7 })
        );
        assert_eq!(store.record_count(), 1);
        assert_eq!(store.file_bytes(), before_bytes);

        drop(store);
        let (store, recovery) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        assert_eq!(recovery.record_count, 1);
        assert_eq!(store.record_count(), 1);
        assert_eq!(store.read_records(1)[0].sequence, 7);
        drop(store);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn archive_rejects_conflicting_sequence_replay_and_foreign_station() {
        let path = path("conflict");
        let (mut store, _) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        store.append_page(&[record(7, 42)]).unwrap();
        assert_eq!(
            store.append_page(&[record(7, 99)]),
            Err(HistoryArchiveError::ConflictingDuplicate { sequence: 7 })
        );
        let mut foreign = record(8, 1);
        foreign.station_id = "station-b".into();
        assert_eq!(
            store.append_page(&[foreign]),
            Err(HistoryArchiveError::ArchiveIdentityMismatch)
        );
        drop(store);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn archive_preserves_bacnet_wildcard_timestamp_components() {
        let mut sample = record(3, 44);
        sample.timestamp["month"] = serde_json::json!(255);
        sample.timestamp["day"] = serde_json::json!(255);
        sample.timestamp["hour"] = serde_json::json!(255);
        assert!(sample.validate().is_ok());
        sample.timestamp["month"] = serde_json::json!(13);
        assert_eq!(
            sample.validate(),
            Err(HistoryArchiveError::InvalidTimestamp)
        );
    }

    #[test]
    fn archive_truncates_only_an_incomplete_final_line() {
        let path = path("tail");
        let (mut store, _) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        store.append_page(&[record(1, 42)]).unwrap();
        drop(store);
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"partial\":").unwrap();
        file.sync_all().unwrap();
        drop(file);
        let (store, recovery) = HistoryArchiveFileStore::open(
            &path,
            "project-a",
            "application-a",
            "station-a",
            "driver-bacnet",
        )
        .unwrap();
        assert!(recovery.truncated_incomplete_tail);
        assert_eq!(recovery.record_count, 1);
        drop(store);
        let _ = fs::remove_file(path);
    }
}
