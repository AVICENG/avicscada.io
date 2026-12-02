//! Bounded, single-writer Critical Event Journal file store.
//!
//! This first storage slice provides exclusive process locking, bounded
//! recovery, torn-tail truncation, append + sync_all and fail-closed poisoning.
//! It intentionally does not provide deduplication, rotation, compaction,
//! protocol ACK, or Alarm Engine publication.

use crate::critical_event_journal::{
    encode_file_header, encode_record, scan_journal_bytes, CriticalEventBatchRecord,
    CriticalEventCodecError, CriticalEventScanError, CRITICAL_EVENT_MAX_JOURNAL_BYTES,
};
use fs2::FileExt;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum CriticalEventStoreError {
    Io {
        operation: &'static str,
        kind: std::io::ErrorKind,
        raw_os_error: Option<i32>,
    },
    Codec(CriticalEventCodecError),
    Scan {
        error: CriticalEventScanError,
        recovery_corruption_count: u64,
    },
    LockUnavailable,
    NotRegularFile,
    Poisoned,
    JournalFull,
    StationIdentityMismatch,
}

impl From<CriticalEventCodecError> for CriticalEventStoreError {
    fn from(value: CriticalEventCodecError) -> Self {
        Self::Codec(value)
    }
}

impl From<CriticalEventScanError> for CriticalEventStoreError {
    fn from(value: CriticalEventScanError) -> Self {
        Self::Scan {
            error: value,
            recovery_corruption_count: 1,
        }
    }
}

fn io_error(operation: &'static str, error: std::io::Error) -> CriticalEventStoreError {
    CriticalEventStoreError::Io {
        operation,
        kind: error.kind(),
        raw_os_error: error.raw_os_error(),
    }
}

fn open_options(path: &Path, create_new: bool) -> Result<File, CriticalEventStoreError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if create_new {
        options.create_new(true);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open the reparse point itself so that
        // metadata validation below can reject it instead of following it.
        options.custom_flags(0x0020_0000);
    }

    options.open(path).map_err(|error| io_error("open", error))
}

fn sync_parent_directory(path: &Path) -> Result<(), CriticalEventStoreError> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|value| !value.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let directory =
            File::open(parent).map_err(|error| io_error("open_parent_directory", error))?;
        directory
            .sync_all()
            .map_err(|error| io_error("sync_parent_directory", error))?;
    }

    // Windows File::sync_all maps to the platform file flush operation. A
    // separate directory-entry durability guarantee is platform/filesystem
    // specific and remains an explicit acceptance item; do not imply that
    // this helper proves power-loss durability of every Windows storage stack.
    #[cfg(windows)]
    {
        let _ = path;
    }

    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CriticalEventStoreDiagnostics {
    pub recovery_header_rewrite_count: u64,
    pub recovery_tail_truncation_count: u64,
    pub recovery_tail_truncation_bytes: u64,
    pub recovery_corruption_count: u64,
    pub append_failure_count: u64,
    pub sync_failure_count: u64,
    pub poisoned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CriticalEventReceiptLevel {
    /// Journal record append and OS file sync barrier completed. This does not
    /// mean Alarm Engine publication or physical protocol acknowledgement.
    DurableCommitted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CriticalEventDurableReceipt {
    pub commit_index: u64,
    pub batch_id: [u8; 16],
    pub level: CriticalEventReceiptLevel,
}

pub struct CriticalEventJournalStore {
    path: PathBuf,
    station_id: String,
    file: File,
    last_commit_index: u64,
    diagnostics: CriticalEventStoreDiagnostics,
}

impl CriticalEventJournalStore {
    pub fn open(path: impl AsRef<Path>, station_id: &str) -> Result<Self, CriticalEventStoreError> {
        let path = path.as_ref().to_path_buf();
        let expected_header = encode_file_header(station_id)?;

        let (file, created) = match open_options(&path, true) {
            Ok(file) => (file, true),
            Err(CriticalEventStoreError::Io {
                kind: std::io::ErrorKind::AlreadyExists,
                ..
            }) => (open_options(&path, false)?, false),
            Err(error) => return Err(error),
        };

        let metadata = file
            .metadata()
            .map_err(|error| io_error("metadata", error))?;
        if !metadata.is_file() {
            return Err(CriticalEventStoreError::NotRegularFile);
        }

        FileExt::try_lock_exclusive(&file).map_err(|_| CriticalEventStoreError::LockUnavailable)?;

        let mut store = Self {
            path,
            station_id: station_id.to_owned(),
            file,
            last_commit_index: 0,
            diagnostics: CriticalEventStoreDiagnostics::default(),
        };

        let file_len = store
            .file
            .metadata()
            .map_err(|error| io_error("metadata_after_lock", error))?
            .len();
        if file_len > CRITICAL_EVENT_MAX_JOURNAL_BYTES as u64 {
            return Err(CriticalEventStoreError::JournalFull);
        }

        if created || file_len == 0 {
            store
                .file
                .seek(SeekFrom::Start(0))
                .map_err(|error| io_error("seek_new_header", error))?;
            store
                .file
                .write_all(&expected_header)
                .map_err(|error| io_error("write_file_header", error))?;
            store
                .file
                .sync_all()
                .map_err(|error| io_error("sync_file_header", error))?;
            sync_parent_directory(&store.path)?;
            return Ok(store);
        }

        // A partial file header can only originate from journal creation:
        // no record can be committed before the complete header is durable.
        // Repair it only when the bytes on disk are an exact prefix of the
        // expected station-bound header; arbitrary/corrupt bytes fail closed.
        if file_len < expected_header.len() as u64 {
            let mut prefix = Vec::with_capacity(file_len as usize);
            store
                .file
                .seek(SeekFrom::Start(0))
                .map_err(|error| io_error("seek_partial_header", error))?;
            (&mut store.file)
                .take(file_len)
                .read_to_end(&mut prefix)
                .map_err(|error| io_error("read_partial_header", error))?;
            if !expected_header.starts_with(&prefix) {
                return Err(CriticalEventStoreError::Scan {
                    error: CriticalEventScanError::Codec(CriticalEventCodecError::Truncated),
                    recovery_corruption_count: 1,
                });
            }
            store
                .file
                .seek(SeekFrom::Start(0))
                .map_err(|error| io_error("seek_header_repair", error))?;
            store
                .file
                .write_all(&expected_header)
                .map_err(|error| io_error("rewrite_partial_header", error))?;
            store
                .file
                .set_len(expected_header.len() as u64)
                .map_err(|error| io_error("set_repaired_header_length", error))?;
            store
                .file
                .sync_all()
                .map_err(|error| io_error("sync_repaired_header", error))?;
            sync_parent_directory(&store.path)?;
            store.diagnostics.recovery_header_rewrite_count = 1;
            return Ok(store);
        }

        let mut bytes = Vec::with_capacity(file_len as usize);
        store
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|error| io_error("seek_recovery", error))?;
        (&mut store.file)
            .take(CRITICAL_EVENT_MAX_JOURNAL_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| io_error("read_recovery", error))?;

        let scan = match scan_journal_bytes(&bytes, station_id) {
            Ok(scan) => scan,
            Err(error) => {
                store.diagnostics.recovery_corruption_count = store
                    .diagnostics
                    .recovery_corruption_count
                    .saturating_add(1);
                return Err(CriticalEventStoreError::Scan {
                    error,
                    recovery_corruption_count: store.diagnostics.recovery_corruption_count,
                });
            }
        };
        if scan.header.station_id != station_id {
            return Err(CriticalEventStoreError::StationIdentityMismatch);
        }

        if scan.discarded_tail_bytes > 0 {
            store
                .file
                .set_len(scan.valid_bytes as u64)
                .map_err(|error| io_error("truncate_torn_tail", error))?;
            store
                .file
                .sync_all()
                .map_err(|error| io_error("sync_torn_tail_truncation", error))?;
            store.diagnostics.recovery_tail_truncation_count = 1;
            store.diagnostics.recovery_tail_truncation_bytes = scan.discarded_tail_bytes as u64;
        }

        store.last_commit_index = scan.last_commit_index;
        store
            .file
            .seek(SeekFrom::End(0))
            .map_err(|error| io_error("seek_append", error))?;
        // Re-establish the parent-directory barrier on every successful open;
        // this also retries a barrier that may have failed during first create.
        sync_parent_directory(&store.path)?;
        Ok(store)
    }

    pub fn append(
        &mut self,
        mut record: CriticalEventBatchRecord,
    ) -> Result<CriticalEventDurableReceipt, CriticalEventStoreError> {
        if self.diagnostics.poisoned {
            return Err(CriticalEventStoreError::Poisoned);
        }

        let next_commit_index = self
            .last_commit_index
            .checked_add(1)
            .ok_or(CriticalEventStoreError::JournalFull)?;
        record.commit_index = next_commit_index;
        if record.station_id != self.station_id {
            return Err(CriticalEventStoreError::StationIdentityMismatch);
        }

        let encoded = encode_record(&record).map_err(CriticalEventStoreError::Codec)?;
        let current_len = match self.file.metadata() {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                self.poison_after_append_failure(false);
                return Err(io_error("metadata_before_append", error));
            }
        };
        if current_len
            .checked_add(encoded.len() as u64)
            .filter(|size| *size <= CRITICAL_EVENT_MAX_JOURNAL_BYTES as u64)
            .is_none()
        {
            return Err(CriticalEventStoreError::JournalFull);
        }

        if let Err(error) = self.file.seek(SeekFrom::End(0)) {
            self.poison_after_append_failure(false);
            return Err(io_error("seek_before_append", error));
        }
        if let Err(error) = self.file.write_all(&encoded) {
            self.poison_after_append_failure(false);
            return Err(io_error("append_record", error));
        }
        if let Err(error) = self.file.sync_all() {
            self.poison_after_append_failure(true);
            return Err(io_error("sync_appended_record", error));
        }

        self.last_commit_index = next_commit_index;
        Ok(CriticalEventDurableReceipt {
            commit_index: next_commit_index,
            batch_id: record.batch_id,
            level: CriticalEventReceiptLevel::DurableCommitted,
        })
    }

    fn poison_after_append_failure(&mut self, sync_failure: bool) {
        self.diagnostics.poisoned = true;
        self.diagnostics.append_failure_count =
            self.diagnostics.append_failure_count.saturating_add(1);
        if sync_failure {
            self.diagnostics.sync_failure_count =
                self.diagnostics.sync_failure_count.saturating_add(1);
        }
    }

    pub fn diagnostics(&self) -> &CriticalEventStoreDiagnostics {
        &self.diagnostics
    }

    pub fn last_commit_index(&self) -> u64 {
        self.last_commit_index
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CriticalEventJournalStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::critical_event_journal::{
        CriticalEvent, EventTimeQuality, CRITICAL_EVENT_FILE_HEADER_SIZE,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_FILE: AtomicU64 = AtomicU64::new(1);

    fn test_path() -> PathBuf {
        let id = NEXT_TEST_FILE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "avic-critical-event-journal-{}-{id}.bin",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    fn sample_record(station_id: &str) -> CriticalEventBatchRecord {
        CriticalEventBatchRecord {
            commit_index: 0,
            generation: 1,
            worker_batch_sequence: 1,
            correlation_id: 1,
            station_id: station_id.to_owned(),
            artifact_id: "artifact-a".to_owned(),
            worker_id: "worker-a".to_owned(),
            session_id: "session-a".to_owned(),
            source_id: "source-a".to_owned(),
            source_profile_id: "profile-a".to_owned(),
            batch_id: [0x11; 16],
            events: vec![CriticalEvent {
                source_event_id: b"evt-1".to_vec(),
                event_class: 1,
                source_sequence: 1,
                timestamp_ns: None,
                time_quality: EventTimeQuality::Unknown,
                idempotency_key: [0x22; 32],
                payload: b"alarm-event".to_vec(),
            }],
        }
    }

    fn cleanup(path: &Path) {
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn repairs_only_exact_prefix_of_partial_file_header() {
        let path = test_path();
        let header = encode_file_header("station-a").unwrap();
        {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .unwrap();
            file.write_all(&header[..31]).unwrap();
            file.sync_all().unwrap();
        }
        {
            let store = CriticalEventJournalStore::open(&path, "station-a").unwrap();
            assert_eq!(store.last_commit_index(), 0);
            assert_eq!(store.diagnostics().recovery_header_rewrite_count, 1);
        }
        assert_eq!(std::fs::metadata(&path).unwrap().len(), header.len() as u64);
        cleanup(&path);
    }

    #[test]
    fn creates_appends_and_recovers_durable_records() {
        let path = test_path();
        {
            let mut store = CriticalEventJournalStore::open(&path, "station-a").unwrap();
            assert_eq!(store.last_commit_index(), 0);
            let receipt = store.append(sample_record("station-a")).unwrap();
            assert_eq!(receipt.level, CriticalEventReceiptLevel::DurableCommitted);
            assert_eq!(receipt.commit_index, 1);
            assert_eq!(store.last_commit_index(), 1);
        }
        {
            let store = CriticalEventJournalStore::open(&path, "station-a").unwrap();
            assert_eq!(store.last_commit_index(), 1);
        }
        cleanup(&path);
    }

    #[test]
    fn second_runtime_cannot_open_same_journal() {
        let path = test_path();
        let first = CriticalEventJournalStore::open(&path, "station-a").unwrap();
        assert!(matches!(
            CriticalEventJournalStore::open(&path, "station-a"),
            Err(CriticalEventStoreError::LockUnavailable)
        ));
        drop(first);
        cleanup(&path);
    }

    #[test]
    fn recovers_and_counts_incomplete_tail() {
        let path = test_path();
        {
            let mut store = CriticalEventJournalStore::open(&path, "station-a").unwrap();
            store.append(sample_record("station-a")).unwrap();
        }
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[b'A', b'V', b'I', b'C', b'E']).unwrap();
        file.sync_all().unwrap();
        drop(file);

        {
            let store = CriticalEventJournalStore::open(&path, "station-a").unwrap();
            assert_eq!(store.last_commit_index(), 1);
            assert_eq!(store.diagnostics().recovery_tail_truncation_count, 1);
            assert_eq!(store.diagnostics().recovery_tail_truncation_bytes, 5);
        }
        let metadata = std::fs::metadata(&path).unwrap();
        assert!(metadata.len() >= CRITICAL_EVENT_FILE_HEADER_SIZE as u64);
        cleanup(&path);
    }

    #[test]
    fn complete_record_corruption_fails_closed_and_is_not_truncated() {
        let path = test_path();
        {
            let mut store = CriticalEventJournalStore::open(&path, "station-a").unwrap();
            store.append(sample_record("station-a")).unwrap();
        }
        let original_len = std::fs::metadata(&path).unwrap().len();
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.seek(SeekFrom::End(-1)).unwrap();
        file.write_all(&[0xFF]).unwrap();
        file.sync_all().unwrap();
        drop(file);

        let corrupt_len = std::fs::metadata(&path).unwrap().len();
        assert!(matches!(
            CriticalEventJournalStore::open(&path, "station-a"),
            Err(CriticalEventStoreError::Scan { .. })
        ));
        assert_eq!(std::fs::metadata(&path).unwrap().len(), corrupt_len);
        assert_eq!(original_len, corrupt_len);
        cleanup(&path);
    }
}
