//! Station-owned durable snapshot journal for BACnet COV delivery state.
//!
//! Each record is a complete validated queue snapshot. A torn final record is
//! truncated during recovery; corruption in a complete record fails closed.
use avic_engineering_core::bacnet_server_cov::{
    BacnetCovSubscriptionTable, BACNET_COV_SCHEMA_VERSION,
};
use avic_engineering_core::bacnet_server_cov_publish::{
    BacnetCovDeliveryQueue, BacnetCovPublisherStateTable,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COMPACTION_NONCE: AtomicU64 = AtomicU64::new(1);

const SCHEMA_VERSION: u16 = 1;
const MAX_JOURNAL_BYTES: u64 = 64 * 1024 * 1024;
const COMPACT_AT_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug)]
pub enum BacnetCovDeliveryStoreError {
    InvalidConfiguration,
    Io(&'static str, std::io::Error),
    LockUnavailable,
    WrongStation,
    UnsupportedSchema(u16),
    CorruptRecord,
    JournalFull,
    QueueInvalid,
    ClockUnavailable,
    ClockOverflow,
}

fn ioerr(op: &'static str, error: std::io::Error) -> BacnetCovDeliveryStoreError {
    BacnetCovDeliveryStoreError::Io(op, error)
}

fn remaining_lifetime_ms(
    expires_at_monotonic_ms: u64,
    saved_monotonic_ms: u64,
    saved_wall_unix_ms: u64,
    now_wall_unix_ms: u64,
) -> u64 {
    expires_at_monotonic_ms
        .saturating_sub(saved_monotonic_ms)
        .saturating_sub(now_wall_unix_ms.saturating_sub(saved_wall_unix_ms))
}

/// A publisher baseline is meaningful only for the exact live subscription
/// revision/generation that produced it. Reject internally consistent-looking
/// but cross-revision snapshots before they can suppress a required COV update.
fn publisher_state_matches_subscriptions(
    publisher_state: &BacnetCovPublisherStateTable,
    subscriptions: &BacnetCovSubscriptionTable,
) -> bool {
    publisher_state.schema_version == BACNET_COV_SCHEMA_VERSION
        && publisher_state.states.iter().all(|(key, state)| {
            subscriptions.subscriptions.get(key).is_some_and(|subscription| {
                state.subscription_revision == subscription.revision
                    && state.station_generation == subscription.station_generation
                    && state.station_generation != 0
                    && state.last_source_revision != 0
                    && !matches!(
                        &state.last_value,
                        avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(value)
                            if !value.is_finite()
                    )
            })
        })
}

#[cfg(unix)]
fn sync_parent_directory(path: &Path) -> Result<(), BacnetCovDeliveryStoreError> {
    let parent = path
        .parent()
        .filter(|value| !value.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| ioerr("sync_parent_directory", error))
}

#[cfg(windows)]
fn sync_parent_directory(_path: &Path) -> Result<(), BacnetCovDeliveryStoreError> {
    // Windows directory-entry durability is filesystem-specific. The data
    // file itself is still flushed after every committed snapshot.
    Ok(())
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

fn compaction_temp_path(path: &Path) -> PathBuf {
    let nonce = COMPACTION_NONCE.fetch_add(1, Ordering::Relaxed);
    let clock_nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(
        ".{name}.compact-{}-{clock_nonce}-{nonce}.tmp",
        std::process::id()
    ))
}

fn atomic_replace(source: &Path, destination: &Path) -> Result<(), BacnetCovDeliveryStoreError> {
    #[cfg(unix)]
    {
        fs::rename(source, destination).map_err(|error| ioerr("atomic_replace", error))?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let source_w: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let destination_w: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();

        // Prefer the Windows replacement API for an existing journal. The
        // stable sidecar lock remains held throughout the operation.
        let replaced = unsafe {
            ReplaceFileW(
                destination_w.as_ptr(),
                source_w.as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if replaced == 0 {
            let replace_error = std::io::Error::last_os_error();
            let moved = unsafe {
                MoveFileExW(
                    source_w.as_ptr(),
                    destination_w.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            };
            if moved == 0 {
                let move_error = std::io::Error::last_os_error();
                return Err(ioerr(
                    "atomic_replace",
                    std::io::Error::new(
                        move_error.kind(),
                        format!("ReplaceFileW: {replace_error}; MoveFileExW: {move_error}"),
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn open_journal_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // MoveFileExW(REPLACE_EXISTING) requires every open handle to the
        // destination to have granted delete sharing, not merely released
        // its byte-range lock. Keep the handle usable while the stable
        // sidecar lock protects the journal across atomic replacement.
        options.share_mode(0x0000_0001 | 0x0000_0002 | 0x0000_0004);
    }
    options.open(path)
}

fn create_compaction_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x0000_0001 | 0x0000_0002 | 0x0000_0004);
    }
    options.open(path)
}

fn wall_clock_unix_ms() -> Result<u64, BacnetCovDeliveryStoreError> {
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| BacnetCovDeliveryStoreError::ClockUnavailable)?;
    u64::try_from(duration.as_millis()).map_err(|_| BacnetCovDeliveryStoreError::ClockOverflow)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotRecord {
    schema_version: u16,
    station_id: String,
    saved_monotonic_ms: u64,
    saved_wall_unix_ms: u64,
    queue: BacnetCovDeliveryQueue,
    subscriptions: BacnetCovSubscriptionTable,
    publisher_state: BacnetCovPublisherStateTable,
    digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq)]
pub struct BacnetCovDeliverySnapshot {
    pub queue: BacnetCovDeliveryQueue,
    pub subscriptions: BacnetCovSubscriptionTable,
    pub publisher_state: BacnetCovPublisherStateTable,
}

#[derive(Debug)]
pub struct BacnetCovDeliveryJournalStore {
    path: PathBuf,
    station_id: String,
    file: File,
    _lock_file: File,
    last_record: Option<Vec<u8>>,
}

impl BacnetCovDeliveryJournalStore {
    pub fn open(
        path: impl AsRef<Path>,
        station_id: &str,
        now_monotonic_ms: u64,
    ) -> Result<(Self, Option<BacnetCovDeliverySnapshot>), BacnetCovDeliveryStoreError> {
        let path = path.as_ref().to_path_buf();
        if !path.is_absolute()
            || station_id.is_empty()
            || station_id.len() > 128
            || station_id.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(BacnetCovDeliveryStoreError::InvalidConfiguration);
        }
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| ioerr("create_parent", error))?;
        }
        // Lock a stable sidecar inode so exclusive ownership survives journal replacement.
        let lock_path = lock_path(&path);
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|error| ioerr("open_lock", error))?;
        FileExt::try_lock_exclusive(&lock_file)
            .map_err(|_| BacnetCovDeliveryStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            lock_file
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| ioerr("secure_lock", error))?;
        }

        let mut file = open_journal_file(&path).map_err(|error| ioerr("open", error))?;
        if !file
            .metadata()
            .map_err(|error| ioerr("metadata", error))?
            .is_file()
        {
            return Err(BacnetCovDeliveryStoreError::InvalidConfiguration);
        }
        // Also lock the journal inode for rolling-upgrade compatibility with
        // earlier binaries that only acquired this lock and know nothing of
        // the stable sidecar lock.
        FileExt::try_lock_exclusive(&file)
            .map_err(|_| BacnetCovDeliveryStoreError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| ioerr("secure_file", error))?;
        }

        let file_len = file
            .metadata()
            .map_err(|error| ioerr("metadata_before_read", error))?
            .len();
        if file_len > MAX_JOURNAL_BYTES {
            return Err(BacnetCovDeliveryStoreError::JournalFull);
        }
        sync_parent_directory(&path)?;
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))
            .map_err(|error| ioerr("seek_recovery", error))?;
        file.read_to_end(&mut bytes)
            .map_err(|error| ioerr("read_recovery", error))?;
        let valid_end = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        if valid_end != bytes.len() {
            file.set_len(valid_end as u64)
                .map_err(|error| ioerr("truncate_torn_tail", error))?;
            file.sync_all()
                .map_err(|error| ioerr("sync_truncation", error))?;
            bytes.truncate(valid_end);
        }

        let now_wall_unix_ms = wall_clock_unix_ms()?;
        let mut recovered = None;
        let mut last_record = None;
        for line in bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let record: SnapshotRecord = serde_json::from_slice(line)
                .map_err(|_| BacnetCovDeliveryStoreError::CorruptRecord)?;
            if record.schema_version != SCHEMA_VERSION {
                return Err(BacnetCovDeliveryStoreError::UnsupportedSchema(
                    record.schema_version,
                ));
            }
            if record.station_id != station_id {
                return Err(BacnetCovDeliveryStoreError::WrongStation);
            }
            let payload = serde_json::to_vec(&(
                record.saved_monotonic_ms,
                record.saved_wall_unix_ms,
                &record.queue,
                &record.subscriptions,
                &record.publisher_state,
            ))
            .map_err(|_| BacnetCovDeliveryStoreError::CorruptRecord)?;
            let digest: [u8; 32] = Sha256::digest(&payload).into();
            if digest != record.digest
                || record
                    .queue
                    .validate_against(&record.subscriptions)
                    .is_err()
                || record.subscriptions.validate().is_err()
                || !publisher_state_matches_subscriptions(
                    &record.publisher_state,
                    &record.subscriptions,
                )
            {
                return Err(BacnetCovDeliveryStoreError::CorruptRecord);
            }
            let mut subscriptions = record.subscriptions;
            let mut queue = record.queue;
            let mut publisher_state = record.publisher_state;
            let mut expired_keys = Vec::new();
            for (key, subscription) in subscriptions.subscriptions.iter_mut() {
                subscription.renewed_at_monotonic_ms = now_monotonic_ms;
                if let Some(deadline) = subscription.expires_at_monotonic_ms {
                    let remaining = remaining_lifetime_ms(
                        deadline,
                        record.saved_monotonic_ms,
                        record.saved_wall_unix_ms,
                        now_wall_unix_ms,
                    );
                    if remaining == 0 {
                        expired_keys.push(key.clone());
                    } else {
                        subscription.expires_at_monotonic_ms = Some(
                            now_monotonic_ms
                                .checked_add(remaining)
                                .ok_or(BacnetCovDeliveryStoreError::ClockOverflow)?,
                        );
                    }
                }
            }
            for key in expired_keys {
                subscriptions.subscriptions.remove(&key);
                publisher_state.states.remove(&key);
                queue.remove_subscription(&key);
            }
            let mut committed_record = line.to_vec();
            committed_record.push(10);
            last_record = Some(committed_record);
            recovered = Some(BacnetCovDeliverySnapshot {
                queue,
                subscriptions,
                publisher_state,
            });
        }

        file.seek(SeekFrom::End(0))
            .map_err(|error| ioerr("seek_append", error))?;
        Ok((
            Self {
                path,
                station_id: station_id.to_owned(),
                file,
                _lock_file: lock_file,
                last_record,
            },
            recovered,
        ))
    }

    /// Append and fsync a full queue snapshot before acknowledging the mutation.
    pub fn persist(
        &mut self,
        queue: &BacnetCovDeliveryQueue,
        subscriptions: &BacnetCovSubscriptionTable,
        publisher_state: &BacnetCovPublisherStateTable,
        now_monotonic_ms: u64,
    ) -> Result<(), BacnetCovDeliveryStoreError> {
        if let Err(error) = queue.validate_against(subscriptions) {
            #[cfg(test)]
            eprintln!("COV journal queue validation failed: {error:?}");
            #[cfg(not(test))]
            let _ = error;
            return Err(BacnetCovDeliveryStoreError::QueueInvalid);
        }
        if let Err(error) = subscriptions.validate() {
            #[cfg(test)]
            eprintln!("COV journal subscription validation failed: {error:?}");
            #[cfg(not(test))]
            let _ = error;
            return Err(BacnetCovDeliveryStoreError::QueueInvalid);
        }
        if !publisher_state_matches_subscriptions(publisher_state, subscriptions) {
            #[cfg(test)]
            eprintln!("COV journal publisher baseline does not match live subscriptions");
            return Err(BacnetCovDeliveryStoreError::QueueInvalid);
        }
        let saved_wall_unix_ms = wall_clock_unix_ms()?;
        let payload = serde_json::to_vec(&(
            now_monotonic_ms,
            saved_wall_unix_ms,
            queue,
            subscriptions,
            publisher_state,
        ))
        .map_err(|_| BacnetCovDeliveryStoreError::CorruptRecord)?;
        let digest: [u8; 32] = Sha256::digest(&payload).into();
        let record = SnapshotRecord {
            schema_version: SCHEMA_VERSION,
            station_id: self.station_id.clone(),
            saved_monotonic_ms: now_monotonic_ms,
            saved_wall_unix_ms,
            queue: queue.clone(),
            subscriptions: subscriptions.clone(),
            publisher_state: publisher_state.clone(),
            digest,
        };
        let mut encoded =
            serde_json::to_vec(&record).map_err(|_| BacnetCovDeliveryStoreError::CorruptRecord)?;
        encoded.push(b'\n');
        let mut current_len = self
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_before_append", error))?
            .len();
        if current_len.saturating_add(encoded.len() as u64) > MAX_JOURNAL_BYTES {
            // Compact the last durable snapshot before refusing a new append.
            self.compact()?;
            current_len = self
                .file
                .metadata()
                .map_err(|error| ioerr("metadata_after_preappend_compaction", error))?
                .len();
        }
        if current_len.saturating_add(encoded.len() as u64) > MAX_JOURNAL_BYTES {
            return Err(BacnetCovDeliveryStoreError::JournalFull);
        }
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|error| ioerr("seek_append", error))?;
        self.file
            .write_all(&encoded)
            .map_err(|error| ioerr("append_snapshot", error))?;
        self.file
            .sync_all()
            .map_err(|error| ioerr("sync_snapshot", error))?;
        self.last_record = Some(encoded);
        if self
            .file
            .metadata()
            .map_err(|error| ioerr("metadata_after_append", error))?
            .len()
            >= COMPACT_AT_BYTES
        {
            self.compact()?;
        }
        Ok(())
    }

    /// Replace append history with the latest committed snapshot while the
    /// stable sidecar lock remains held across replacement and file reopening.
    pub fn compact(&mut self) -> Result<(), BacnetCovDeliveryStoreError> {
        let temp_path = compaction_temp_path(&self.path);
        let result = (|| {
            let mut temp = create_compaction_file(&temp_path)
                .map_err(|error| ioerr("create_compaction_temp", error))?;
            // Lock the replacement inode before it becomes the journal path.
            // This preserves compatibility with old binaries that lock only
            // the journal file and closes the rename-to-relock race.
            FileExt::try_lock_exclusive(&temp)
                .map_err(|_| BacnetCovDeliveryStoreError::LockUnavailable)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                temp.set_permissions(fs::Permissions::from_mode(0o600))
                    .map_err(|error| ioerr("secure_compaction_temp", error))?;
            }
            if let Some(record) = self.last_record.as_ref() {
                temp.write_all(record)
                    .map_err(|error| ioerr("write_compaction_snapshot", error))?;
            }
            temp.sync_all()
                .map_err(|error| ioerr("sync_compaction_temp", error))?;
            // Windows byte-range locks can prevent the locked temporary inode
            // from being renamed. The stable sidecar lock remains held across
            // this operation; release the compatibility inode lock only for
            // the atomic replacement, then reacquire it on the new journal.
            #[cfg(windows)]
            {
                FileExt::unlock(&temp).map_err(|error| ioerr("unlock_compaction_temp", error))?;
                FileExt::unlock(&self.file)
                    .map_err(|error| ioerr("unlock_current_journal", error))?;

                // Windows replacement must run with *no open handle* to either
                // the old destination or the temporary source. Merely granting
                // FILE_SHARE_DELETE is insufficient on all supported filesystems.
                // Keep the stable sidecar lock alive in a temporary field slot
                // while both data-file handles are closed.
                let sidecar_handle = self
                    ._lock_file
                    .try_clone()
                    .map_err(|error| ioerr("clone_stable_lock_for_compaction", error))?;
                let old_journal = std::mem::replace(&mut self.file, sidecar_handle);
                drop(old_journal);
                drop(temp);

                if let Err(error) = atomic_replace(&temp_path, &self.path) {
                    let restored = open_journal_file(&self.path).map_err(|restore| {
                        ioerr("reopen_journal_after_replace_failure", restore)
                    })?;
                    FileExt::try_lock_exclusive(&restored)
                        .map_err(|_| BacnetCovDeliveryStoreError::LockUnavailable)?;
                    self.file = restored;
                    return Err(error);
                }

                let mut replacement = open_journal_file(&self.path)
                    .map_err(|error| ioerr("reopen_replaced_journal", error))?;
                FileExt::try_lock_exclusive(&replacement)
                    .map_err(|_| BacnetCovDeliveryStoreError::LockUnavailable)?;
                replacement
                    .seek(SeekFrom::End(0))
                    .map_err(|error| ioerr("seek_replaced_journal", error))?;
                self.file = replacement;
            }
            #[cfg(not(windows))]
            {
                atomic_replace(&temp_path, &self.path)?;
                // The file cursor is already at EOF after write_all. Swap the
                // locked handle immediately after replacement, before directory
                // sync can fail; future operations must never append to the now
                // unlinked old inode after a post-rename durability error.
                self.file = temp;
            }
            sync_parent_directory(&self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "avic-cov-journal-{}-{nonce}.wal",
            std::process::id()
        ))
    }

    #[test]
    fn publisher_baseline_must_match_subscription_revision_and_generation() {
        use avic_engineering_core::bacnet_server_contract::{BacnetObjectId, BacnetServerValue};
        use avic_engineering_core::bacnet_server_cov::{
            BacnetCovPropertyReference, BacnetCovSubscribeRequest, BacnetCovSubscriber,
            BacnetCovSubscription,
        };
        use avic_engineering_core::bacnet_server_cov_publish::BacnetCovPublisherState;

        let subscription = BacnetCovSubscription::new(
            BacnetCovSubscribeRequest {
                subscriber: BacnetCovSubscriber {
                    address: "192.0.2.77".into(),
                    port: 47_808,
                    process_id: 7,
                },
                monitored_object: BacnetObjectId {
                    object_type: 2,
                    instance: 77,
                },
                monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                confirmed_notifications: true,
                lifetime_seconds: 120,
                cov_increment: None,
            },
            1_000,
            9,
        )
        .unwrap();
        let key = subscription.key();
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        subscriptions.insert(subscription.clone()).unwrap();
        let baseline = BacnetCovPublisherState {
            subscription_revision: subscription.revision,
            station_generation: subscription.station_generation,
            last_source_revision: 12,
            last_value: BacnetServerValue::Real(23.5),
        };
        let mut publisher_state = BacnetCovPublisherStateTable {
            schema_version: BACNET_COV_SCHEMA_VERSION,
            states: std::collections::BTreeMap::from([(key.clone(), baseline.clone())]),
        };
        assert!(publisher_state_matches_subscriptions(
            &publisher_state,
            &subscriptions
        ));

        publisher_state
            .states
            .get_mut(&key)
            .unwrap()
            .subscription_revision += 1;
        assert!(!publisher_state_matches_subscriptions(
            &publisher_state,
            &subscriptions
        ));
        publisher_state.states.insert(
            key.clone(),
            BacnetCovPublisherState {
                station_generation: subscription.station_generation + 1,
                ..baseline.clone()
            },
        );
        assert!(!publisher_state_matches_subscriptions(
            &publisher_state,
            &subscriptions
        ));
        publisher_state.states.insert(
            key,
            BacnetCovPublisherState {
                last_value: BacnetServerValue::Real(f64::NAN),
                ..baseline
            },
        );
        assert!(!publisher_state_matches_subscriptions(
            &publisher_state,
            &subscriptions
        ));
    }

    #[test]
    fn subscription_lifetime_expires_during_station_downtime() {
        assert_eq!(
            remaining_lifetime_ms(120_000, 1_000, 10_000, 70_000),
            59_000
        );
        assert_eq!(remaining_lifetime_ms(120_000, 1_000, 10_000, 130_000), 0);
        // A backwards wall-clock adjustment never extends beyond the
        // remaining duration recorded at the last durable checkpoint.
        assert_eq!(
            remaining_lifetime_ms(120_000, 1_000, 70_000, 10_000),
            119_000
        );
    }

    #[test]
    fn snapshot_recovers_and_truncates_only_torn_final_record() {
        let path = test_path();
        let queue = BacnetCovDeliveryQueue::default();
        {
            let (mut store, recovered) =
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 0).unwrap();
            assert!(recovered.is_none());
            store
                .persist(
                    &queue,
                    &BacnetCovSubscriptionTable::default(),
                    &BacnetCovPublisherStateTable::default(),
                    0,
                )
                .unwrap();
        }
        {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(b"{torn").unwrap();
            file.sync_all().unwrap();
        }
        {
            let (_store, recovered) =
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 100).unwrap();
            let recovered = recovered.unwrap();
            assert_eq!(recovered.queue, queue);
            assert!(recovered.subscriptions.subscriptions.is_empty());
        }
        let _ = fs::remove_file(path);
    }

    #[test]
    fn compaction_keeps_latest_snapshot_and_stable_single_writer_lock() {
        let path = test_path();
        let queue = BacnetCovDeliveryQueue::default();
        let subscriptions = BacnetCovSubscriptionTable::default();
        let publisher_state = BacnetCovPublisherStateTable::default();
        {
            let (mut store, _) =
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 0).unwrap();
            for now in 0..8 {
                store
                    .persist(&queue, &subscriptions, &publisher_state, now)
                    .unwrap();
            }
            let before = fs::metadata(&path).unwrap().len();
            assert!(matches!(
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 9),
                Err(BacnetCovDeliveryStoreError::LockUnavailable)
            ));
            let legacy_reader = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap();
            assert!(FileExt::try_lock_exclusive(&legacy_reader).is_err());
            drop(legacy_reader);

            store.compact().unwrap();
            let after = fs::metadata(&path).unwrap().len();
            assert!(after < before);
            // Both the sidecar and replacement inode remain exclusively locked.
            assert!(matches!(
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 10),
                Err(BacnetCovDeliveryStoreError::LockUnavailable)
            ));
            let legacy_reader = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap();
            assert!(FileExt::try_lock_exclusive(&legacy_reader).is_err());
        }
        {
            let (_store, recovered) =
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 11).unwrap();
            assert_eq!(recovered.unwrap().queue, queue);
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(lock_path(&path));
    }

    #[test]
    fn journal_restart_requeues_in_flight_cov_delivery_for_worker_redelivery() {
        use avic_engineering_core::bacnet_server_contract::{BacnetObjectId, BacnetServerValue};
        use avic_engineering_core::bacnet_server_cov::{
            BacnetCovPropertyReference, BacnetCovSubscribeRequest, BacnetCovSubscriber,
            BacnetCovSubscription,
        };
        use avic_engineering_core::bacnet_server_cov_publish::BacnetCovDeliveryCandidate;

        let path = test_path();
        let subscriber = BacnetCovSubscriber {
            address: "127.0.0.1".into(),
            port: 47_808,
            process_id: 44,
        };
        let object = BacnetObjectId {
            object_type: 2,
            instance: 7,
        };
        let subscription = BacnetCovSubscription::new(
            BacnetCovSubscribeRequest {
                subscriber: subscriber.clone(),
                monitored_object: object,
                monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                confirmed_notifications: true,
                lifetime_seconds: 120,
                cov_increment: None,
            },
            1_000,
            4,
        )
        .unwrap();
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        subscriptions.insert(subscription.clone()).unwrap();
        let candidate = BacnetCovDeliveryCandidate {
            subscription_key: subscription.key(),
            subscription_revision: subscription.revision,
            station_generation: subscription.station_generation,
            subscriber: subscriber.clone(),
            monitored_object: object,
            monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
            confirmed_notifications: true,
            source_revision: 91,
            value: BacnetServerValue::Real(23.5),
            time_remaining_seconds: 30,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        queue.enqueue(candidate.clone()).unwrap();
        let first_lease = queue.claim_next(&subscriber, 1_000, 30_000).unwrap();
        assert_eq!(first_lease.attempt, 1);

        {
            let (mut store, _) =
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 1_000).unwrap();
            store
                .persist(
                    &queue,
                    &subscriptions,
                    &BacnetCovPublisherStateTable::default(),
                    1_000,
                )
                .unwrap();
        }

        {
            let (_store, recovered) =
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 5).unwrap();
            let mut recovered = recovered.unwrap();
            assert_eq!(recovered.queue.in_flight_len(), 1);
            assert_eq!(recovered.queue.recover_after_restart(5), 1);
            // Restart recovery schedules the first retry using the normal
            // exponential backoff (25 ms for attempt one).
            let retry = recovered.queue.claim_next(&subscriber, 30, 1_000).unwrap();
            assert_eq!(retry.attempt, 2);
            assert_eq!(retry.candidate, candidate);
            assert_ne!(retry.delivery_id, first_lease.delivery_id);
            // A late settlement from the pre-crash lease must not complete
            // the newly issued lease, even though it refers to the same source.
            assert!(recovered.queue.complete(first_lease.delivery_id).is_none());
            assert_eq!(recovered.queue.in_flight_len(), 1);
            assert_eq!(recovered.queue.complete(retry.delivery_id), Some(candidate));
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(lock_path(&path));
    }

    #[test]
    fn snapshot_rejects_another_station_identity() {
        let path = test_path();
        {
            let (mut store, _) =
                BacnetCovDeliveryJournalStore::open(&path, "station-a", 0).unwrap();
            store
                .persist(
                    &BacnetCovDeliveryQueue::default(),
                    &BacnetCovSubscriptionTable::default(),
                    &BacnetCovPublisherStateTable::default(),
                    0,
                )
                .unwrap();
        }
        assert!(matches!(
            BacnetCovDeliveryJournalStore::open(&path, "station-b", 0),
            Err(BacnetCovDeliveryStoreError::WrongStation)
        ));
        let _ = fs::remove_file(path);
    }
}
