//! Durable append-only audit journal with a SHA-256 hash chain.
//!
//! The chain detects in-file mutation, deletion and reordering. Truncation of
//! the final records is detectable only when the latest head hash is anchored
//! outside this file (for example in a remote audit archive).

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    error::Error,
    fmt,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub const AUDIT_GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub event_id: String,
    pub occurred_at: String,
    pub actor_id: String,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub outcome: String,
    pub details: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub event_id: String,
    pub occurred_at: String,
    pub actor_id: String,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub outcome: String,
    pub details: Value,
    pub previous_hash: String,
    pub record_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditVerification {
    pub records: usize,
    pub head_hash: String,
}

#[derive(Debug)]
pub enum AuditError {
    Io(std::io::Error),
    Json(serde_json::Error),
    InvalidEvent(&'static str),
    CorruptLine(usize),
    IdempotencyConflict,
    TrustedHeadMismatch { expected: String, actual: String },
}

impl fmt::Display for AuditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "audit I/O error: {error}"),
            Self::Json(error) => write!(f, "audit JSON error: {error}"),
            Self::InvalidEvent(field) => write!(f, "invalid audit event field: {field}"),
            Self::CorruptLine(line) => write!(f, "audit chain integrity failure at line {line}"),
            Self::IdempotencyConflict => {
                write!(f, "audit event id was reused with different content")
            }
            Self::TrustedHeadMismatch { expected, actual } => {
                write!(
                    f,
                    "audit trusted head mismatch: expected {expected}, got {actual}"
                )
            }
        }
    }
}

impl Error for AuditError {}

impl From<std::io::Error> for AuditError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for AuditError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

#[derive(Clone, Debug)]
pub struct AuditChain {
    path: PathBuf,
}

impl AuditChain {
    /// Open or create the journal. Existing content is verified before use;
    /// corrupted journals fail closed and are never silently repaired.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AuditError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let chain = Self { path };
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&chain.path)?;
        file.lock_exclusive()?;
        let content = read_content(&mut file)?;
        verify_content(&content)?;
        Ok(chain)
    }

    pub fn append(&self, event: AuditEvent) -> Result<AuditRecord, AuditError> {
        validate_event(&event)?;
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(&self.path)?;
        file.lock_exclusive()?;
        let content = read_content(&mut file)?;
        let records = verify_content(&content)?;

        if let Some(existing) = records
            .iter()
            .find(|record| record.event_id == event.event_id)
        {
            if record_matches_event(existing, &event) {
                return Ok(existing.clone());
            }
            return Err(AuditError::IdempotencyConflict);
        }

        let previous_hash = records
            .last()
            .map(|record| record.record_hash.clone())
            .unwrap_or_else(|| AUDIT_GENESIS.to_owned());
        let mut record = AuditRecord {
            event_id: event.event_id,
            occurred_at: event.occurred_at,
            actor_id: event.actor_id,
            action: event.action,
            resource_type: event.resource_type,
            resource_id: event.resource_id,
            outcome: event.outcome,
            details: event.details,
            previous_hash,
            record_hash: String::new(),
        };
        record.record_hash = hash_record(&record)?;
        let encoded = serde_json::to_vec(&record)?;
        file.write_all(&encoded)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(record)
    }

    pub fn verify(&self) -> Result<AuditVerification, AuditError> {
        let mut file = OpenOptions::new().read(true).open(&self.path)?;
        file.lock_shared()?;
        let content = read_content(&mut file)?;
        let records = verify_content(&content)?;
        Ok(verification(&records))
    }

    /// Compare the local chain head with a value retained outside this file.
    /// This is required to detect deletion/truncation of a valid tail.
    pub fn verify_against_trusted_head(
        &self,
        expected_head: &str,
    ) -> Result<AuditVerification, AuditError> {
        let result = self.verify()?;
        if result.head_hash != expected_head {
            return Err(AuditError::TrustedHeadMismatch {
                expected: expected_head.to_owned(),
                actual: result.head_hash,
            });
        }
        Ok(result)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn read_content(file: &mut File) -> Result<String, AuditError> {
    file.seek(SeekFrom::Start(0))?;
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    Ok(content)
}

fn verify_content(content: &str) -> Result<Vec<AuditRecord>, AuditError> {
    if !content.is_empty() && !content.ends_with('\n') {
        return Err(AuditError::CorruptLine(content.lines().count()));
    }
    let mut records = Vec::new();
    let mut previous_hash = AUDIT_GENESIS.to_owned();
    let mut event_ids = HashSet::new();

    for (index, line) in content.lines().enumerate() {
        let line_number = index + 1;
        let record: AuditRecord =
            serde_json::from_str(line).map_err(|_| AuditError::CorruptLine(line_number))?;
        if validate_record(&record).is_err()
            || !event_ids.insert(record.event_id.clone())
            || record.previous_hash != previous_hash
            || hash_record(&record).map_err(|_| AuditError::CorruptLine(line_number))?
                != record.record_hash
        {
            return Err(AuditError::CorruptLine(line_number));
        }
        previous_hash = record.record_hash.clone();
        records.push(record);
    }
    Ok(records)
}

fn validate_event(event: &AuditEvent) -> Result<(), AuditError> {
    for (name, value) in [
        ("event_id", event.event_id.as_str()),
        ("occurred_at", event.occurred_at.as_str()),
        ("actor_id", event.actor_id.as_str()),
        ("action", event.action.as_str()),
        ("resource_type", event.resource_type.as_str()),
        ("resource_id", event.resource_id.as_str()),
        ("outcome", event.outcome.as_str()),
    ] {
        if value.trim().is_empty() {
            return Err(AuditError::InvalidEvent(name));
        }
    }
    if !event.details.is_object() {
        return Err(AuditError::InvalidEvent("details"));
    }
    Ok(())
}

fn validate_record(record: &AuditRecord) -> Result<(), AuditError> {
    validate_event(&AuditEvent {
        event_id: record.event_id.clone(),
        occurred_at: record.occurred_at.clone(),
        actor_id: record.actor_id.clone(),
        action: record.action.clone(),
        resource_type: record.resource_type.clone(),
        resource_id: record.resource_id.clone(),
        outcome: record.outcome.clone(),
        details: record.details.clone(),
    })?;
    if !is_hash(&record.previous_hash) || !is_hash(&record.record_hash) {
        return Err(AuditError::InvalidEvent("hash"));
    }
    Ok(())
}

fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn record_matches_event(record: &AuditRecord, event: &AuditEvent) -> bool {
    record.event_id == event.event_id
        && record.occurred_at == event.occurred_at
        && record.actor_id == event.actor_id
        && record.action == event.action
        && record.resource_type == event.resource_type
        && record.resource_id == event.resource_id
        && record.outcome == event.outcome
        && record.details == event.details
}

fn hash_record(record: &AuditRecord) -> Result<String, AuditError> {
    // Match Python AuditService canonical JSON: UTF-8, sorted keys, compact
    // separators, Unicode preserved, with previous_hash included.
    let fields: BTreeMap<String, Value> = [
        ("action", json!(record.action)),
        ("actor_id", json!(record.actor_id)),
        ("details", record.details.clone()),
        ("event_id", json!(record.event_id)),
        ("occurred_at", json!(record.occurred_at)),
        ("outcome", json!(record.outcome)),
        ("previous_hash", json!(record.previous_hash)),
        ("resource_id", json!(record.resource_id)),
        ("resource_type", json!(record.resource_type)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect();
    let canonical = serde_json::to_vec(&fields)?;
    let digest = Sha256::digest(canonical);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in digest {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(encoded)
}

fn verification(records: &[AuditRecord]) -> AuditVerification {
    AuditVerification {
        records: records.len(),
        head_hash: records
            .last()
            .map(|record| record.record_hash.clone())
            .unwrap_or_else(|| AUDIT_GENESIS.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::Arc, thread};
    use tempfile::tempdir;

    fn event(id: &str, action: &str) -> AuditEvent {
        AuditEvent {
            event_id: id.to_owned(),
            occurred_at: "2026-12-08T10:00:00+00:00".to_owned(),
            actor_id: "engineer-1".to_owned(),
            action: action.to_owned(),
            resource_type: "station".to_owned(),
            resource_id: "station-A".to_owned(),
            outcome: "success".to_owned(),
            details: json!({"note": "проверка", "revision": 3}),
        }
    }

    #[test]
    fn append_and_verify_hash_chain() {
        let directory = tempdir().unwrap();
        let chain = AuditChain::open(directory.path().join("audit.jsonl")).unwrap();
        let first = chain.append(event("event-1", "station.start")).unwrap();
        let second = chain.append(event("event-2", "station.stop")).unwrap();
        assert_eq!(first.previous_hash, AUDIT_GENESIS);
        // Golden vector generated with Python AuditService canonical JSON rules.
        assert_eq!(
            first.record_hash,
            "ee5fc750d16e0efed541029c61904046d51b6d084fe277bdc05cfe692f5efbf2"
        );
        assert_eq!(second.previous_hash, first.record_hash);
        let verified = chain.verify().unwrap();
        assert_eq!(verified.records, 2);
        assert_eq!(verified.head_hash, second.record_hash);
    }

    #[test]
    fn idempotency_returns_existing_record_and_rejects_reuse_with_other_content() {
        let directory = tempdir().unwrap();
        let chain = AuditChain::open(directory.path().join("audit.jsonl")).unwrap();
        let first = chain.append(event("event-1", "station.start")).unwrap();
        assert_eq!(
            chain.append(event("event-1", "station.start")).unwrap(),
            first
        );
        assert!(matches!(
            chain.append(event("event-1", "station.stop")),
            Err(AuditError::IdempotencyConflict)
        ));
        assert_eq!(chain.verify().unwrap().records, 1);
    }

    #[test]
    fn modified_record_fails_verification_and_open_fails_closed() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("audit.jsonl");
        let chain = AuditChain::open(&path).unwrap();
        chain.append(event("event-1", "station.start")).unwrap();
        let content = fs::read_to_string(&path)
            .unwrap()
            .replace("station.start", "station.stop");
        fs::write(&path, content).unwrap();
        assert!(matches!(chain.verify(), Err(AuditError::CorruptLine(1))));
        assert!(matches!(
            AuditChain::open(&path),
            Err(AuditError::CorruptLine(1))
        ));
    }

    #[test]
    fn missing_terminal_newline_fails_closed() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("audit.jsonl");
        let chain = AuditChain::open(&path).unwrap();
        chain.append(event("event-1", "station.start")).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        fs::write(&path, content.trim_end_matches('\n')).unwrap();
        assert!(matches!(chain.verify(), Err(AuditError::CorruptLine(1))));
    }

    #[test]
    fn reordered_records_fail_verification() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("audit.jsonl");
        let chain = AuditChain::open(&path).unwrap();
        chain.append(event("event-1", "station.start")).unwrap();
        chain.append(event("event-2", "station.stop")).unwrap();
        let lines: Vec<_> = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        fs::write(&path, format!("{}\n{}\n", lines[1], lines[0])).unwrap();
        assert!(matches!(chain.verify(), Err(AuditError::CorruptLine(1))));
    }

    #[test]
    fn trusted_head_detects_valid_tail_truncation() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("audit.jsonl");
        let chain = AuditChain::open(&path).unwrap();
        chain.append(event("event-1", "station.start")).unwrap();
        let second = chain.append(event("event-2", "station.stop")).unwrap();
        let trusted_head = second.record_hash;
        let content = fs::read_to_string(&path).unwrap();
        let first_line = content.lines().next().unwrap().to_owned() + "\n";
        fs::write(&path, first_line).unwrap();
        assert!(matches!(
            chain.verify_against_trusted_head(&trusted_head),
            Err(AuditError::TrustedHeadMismatch { .. })
        ));
    }

    #[test]
    fn concurrent_appends_are_serialized_and_remain_verifiable() {
        let directory = tempdir().unwrap();
        let chain = Arc::new(AuditChain::open(directory.path().join("audit.jsonl")).unwrap());
        let threads: Vec<_> = (0..12)
            .map(|index| {
                let chain = Arc::clone(&chain);
                thread::spawn(move || {
                    chain
                        .append(event(&format!("event-{index}"), "point.write"))
                        .unwrap();
                })
            })
            .collect();
        for worker in threads {
            worker.join().unwrap();
        }
        assert_eq!(chain.verify().unwrap().records, 12);
    }

    #[test]
    fn rejects_empty_fields_and_non_object_details() {
        let directory = tempdir().unwrap();
        let chain = AuditChain::open(directory.path().join("audit.jsonl")).unwrap();
        let mut invalid = event("event-1", "station.start");
        invalid.actor_id = " ".to_owned();
        assert!(matches!(
            chain.append(invalid),
            Err(AuditError::InvalidEvent("actor_id"))
        ));
        let mut invalid_details = event("event-2", "station.start");
        invalid_details.details = json!(["not", "an", "object"]);
        assert!(matches!(
            chain.append(invalid_details),
            Err(AuditError::InvalidEvent("details"))
        ));
    }
}
