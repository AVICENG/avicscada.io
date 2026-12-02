//! Bounded binary decoder for protected Station credential bootstrap batches.
//!
//! The caller must authenticate the OS peer before invoking this decoder and
//! validate the one-time challenge before applying the returned provisions.
//! This module does not perform I/O, replay admission, or provider mutation.

use crate::session_auth::SessionContext;
use crate::station_control_handshake::ProvisionedStationControlCredential;
use std::collections::BTreeSet;
use std::io;
use zeroize::{Zeroize, Zeroizing};

pub const BOOTSTRAP_MAGIC: &[u8; 8] = b"AVICBTP1";
pub const BOOTSTRAP_VERSION: u16 = 1;
pub const MAX_BOOTSTRAP_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_BOOTSTRAP_CREDENTIALS: usize = 1024;
pub const MAX_BOOTSTRAP_TEXT_BYTES: usize = 128;
pub const MIN_BOOTSTRAP_SECRET_BYTES: usize = 32;
pub const MAX_BOOTSTRAP_SECRET_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootstrapExpectedScope {
    pub station_id: String,
    pub artifact_id: String,
    pub generation: u64,
    pub supervisor_epoch: u64,
}

impl BootstrapExpectedScope {
    pub fn validate(&self) -> io::Result<()> {
        for value in [&self.station_id, &self.artifact_id] {
            if value.trim().is_empty()
                || value.len() > MAX_BOOTSTRAP_TEXT_BYTES
                || value.bytes().any(|byte| byte.is_ascii_control())
            {
                return Err(invalid("invalid trusted bootstrap scope"));
            }
        }
        if self.generation == 0 || self.supervisor_epoch == 0 {
            return Err(invalid("bootstrap Generation and Supervisor Epoch must be nonzero"));
        }
        Ok(())
    }
}

pub struct DecodedCredentialBootstrapBatch {
    pub transaction_id: [u8; 16],
    pub challenge: [u8; 32],
    pub supervisor_epoch: u64,
    pub artifact_generation: u64,
    pub credentials: Vec<ProvisionedStationControlCredential>,
}

impl std::fmt::Debug for DecodedCredentialBootstrapBatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DecodedCredentialBootstrapBatch")
            .field("transaction_id", &self.transaction_id)
            .field("challenge", &"[REDACTED]")
            .field("supervisor_epoch", &self.supervisor_epoch)
            .field("artifact_generation", &self.artifact_generation)
            .field("credential_count", &self.credentials.len())
            .finish()
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, length: usize) -> io::Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| invalid("truncated credential bootstrap frame"))?;
        let value = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(value)
    }

    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_be_bytes(
            self.take(2)?.try_into().expect("fixed-width slice"),
        ))
    }

    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_be_bytes(
            self.take(8)?.try_into().expect("fixed-width slice"),
        ))
    }

    fn text(&mut self) -> io::Result<String> {
        let length = self.u16()? as usize;
        if !(1..=MAX_BOOTSTRAP_TEXT_BYTES).contains(&length) {
            return Err(invalid("bootstrap text field length is outside bounds"));
        }
        let value = std::str::from_utf8(self.take(length)?)
            .map_err(|_| invalid("bootstrap text field is not UTF-8"))?;
        if value.trim().is_empty() || value.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(invalid("bootstrap text field contains invalid characters"));
        }
        Ok(value.to_owned())
    }

    fn finish(self) -> io::Result<()> {
        if self.offset != self.bytes.len() {
            return Err(invalid("trailing bytes in credential bootstrap frame"));
        }
        Ok(())
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn nonzero(bytes: &[u8]) -> bool {
    bytes.iter().any(|byte| *byte != 0)
}

struct FrameWiper<'a>(&'a mut [u8]);

impl Drop for FrameWiper<'_> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Decode one complete bounded batch. The input buffer is always zeroized on
/// return, including malformed-frame paths; callers must treat it as consumed.
///
/// Wire layout (network byte order):
/// magic[8], version[u16], transaction_id[16], challenge[32],
/// supervisor_epoch[u64], artifact_generation[u64], count[u16], then count
/// records: key_id[text], station_id[text], worker_id[text],
/// driver_instance_id[text], artifact_id[text], generation[u64],
/// session_id[text], control_revision[u64], protocol_version[u16],
/// capability_digest[32], secret_length[u16], secret[secret_length].
///
/// The epoch and scope are checked against trusted caller-supplied values, not
/// accepted from the payload as authority. SessionContext templates use epoch
/// zero so the existing credential provider binds the live epoch at resolve.
pub fn decode_credential_bootstrap_batch(
    frame: &mut [u8],
    expected: &BootstrapExpectedScope,
) -> io::Result<DecodedCredentialBootstrapBatch> {
    let wiper = FrameWiper(frame);
    decode_credential_bootstrap_batch_inner(&wiper.0, expected)
}

fn decode_credential_bootstrap_batch_inner(
    frame: &[u8],
    expected: &BootstrapExpectedScope,
) -> io::Result<DecodedCredentialBootstrapBatch> {
    expected.validate()?;
    if frame.is_empty() || frame.len() > MAX_BOOTSTRAP_FRAME_BYTES {
        return Err(invalid("credential bootstrap frame size is outside bounds"));
    }

    let mut cursor = Cursor::new(frame);
    if cursor.take(BOOTSTRAP_MAGIC.len())? != BOOTSTRAP_MAGIC {
        return Err(invalid("credential bootstrap magic mismatch"));
    }
    if cursor.u16()? != BOOTSTRAP_VERSION {
        return Err(invalid("unsupported credential bootstrap version"));
    }
    let transaction_id: [u8; 16] = cursor.take(16)?.try_into().expect("fixed-width slice");
    let challenge: [u8; 32] = cursor.take(32)?.try_into().expect("fixed-width slice");
    let supervisor_epoch = cursor.u64()?;
    let artifact_generation = cursor.u64()?;
    let count = cursor.u16()? as usize;

    if !nonzero(&transaction_id) || !nonzero(&challenge) {
        return Err(invalid("bootstrap transaction ID and challenge must be nonzero"));
    }
    if supervisor_epoch != expected.supervisor_epoch
        || artifact_generation != expected.generation
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "credential bootstrap Supervisor Epoch or Generation mismatch",
        ));
    }
    if !(1..=MAX_BOOTSTRAP_CREDENTIALS).contains(&count) {
        return Err(invalid("credential bootstrap entry count is outside bounds"));
    }

    let mut credentials = Vec::with_capacity(count);
    let mut key_ids = BTreeSet::new();
    let mut session_ids = BTreeSet::new();
    for _ in 0..count {
        let key_id = cursor.text()?;
        if !key_ids.insert(key_id.clone()) {
            return Err(invalid("duplicate credential bootstrap key ID"));
        }
        let station_id = cursor.text()?;
        let worker_id = cursor.text()?;
        let driver_instance_id = cursor.text()?;
        let artifact_id = cursor.text()?;
        let generation = cursor.u64()?;
        let session_id = cursor.text()?;
        let control_revision = cursor.u64()?;
        let protocol_version = cursor.u16()?;
        let capability_digest: [u8; 32] =
            cursor.take(32)?.try_into().expect("fixed-width slice");
        let secret_length = cursor.u16()? as usize;
        if !(MIN_BOOTSTRAP_SECRET_BYTES..=MAX_BOOTSTRAP_SECRET_BYTES)
            .contains(&secret_length)
        {
            return Err(invalid("credential bootstrap secret length is outside bounds"));
        }
        let mut secret = Zeroizing::new(cursor.take(secret_length)?.to_vec());

        if station_id != expected.station_id
            || artifact_id != expected.artifact_id
            || generation != expected.generation
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential bootstrap Station or Artifact scope mismatch",
            ));
        }
        if !session_ids.insert(session_id.clone()) {
            return Err(invalid("duplicate credential bootstrap session ID"));
        }
        if control_revision == 0 || protocol_version != 1 || !nonzero(&capability_digest) {
            return Err(invalid("credential bootstrap revision, supported protocol version or digest is invalid"));
        }

        let context_template = SessionContext {
            station_id,
            worker_id,
            driver_instance_id,
            artifact_id,
            generation,
            epoch: 0,
            session_id,
            control_revision,
            protocol_version,
        };
        let provision = ProvisionedStationControlCredential::new(
            key_id,
            context_template,
            capability_digest,
            std::mem::take(&mut *secret),
        )?;
        credentials.push(provision);
    }
    cursor.finish()?;

    Ok(DecodedCredentialBootstrapBatch {
        transaction_id,
        challenge,
        supervisor_epoch,
        artifact_generation,
        credentials,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append_text(frame: &mut Vec<u8>, value: &str) {
        frame.extend_from_slice(&(value.len() as u16).to_be_bytes());
        frame.extend_from_slice(value.as_bytes());
    }

    fn valid_frame() -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(BOOTSTRAP_MAGIC);
        frame.extend_from_slice(&BOOTSTRAP_VERSION.to_be_bytes());
        frame.extend_from_slice(&[0x11; 16]);
        frame.extend_from_slice(&[0x22; 32]);
        frame.extend_from_slice(&7u64.to_be_bytes());
        frame.extend_from_slice(&19u64.to_be_bytes());
        frame.extend_from_slice(&1u16.to_be_bytes());
        append_text(&mut frame, "station-key-1");
        append_text(&mut frame, "station-a");
        append_text(&mut frame, "worker-a");
        append_text(&mut frame, "driver-a");
        append_text(&mut frame, "artifact-a");
        frame.extend_from_slice(&19u64.to_be_bytes());
        append_text(&mut frame, "session-a");
        frame.extend_from_slice(&1u64.to_be_bytes());
        frame.extend_from_slice(&1u16.to_be_bytes());
        frame.extend_from_slice(&[0x33; 32]);
        frame.extend_from_slice(&32u16.to_be_bytes());
        frame.extend_from_slice(&[0x44; 32]);
        frame
    }

    fn expected() -> BootstrapExpectedScope {
        BootstrapExpectedScope {
            station_id: "station-a".to_owned(),
            artifact_id: "artifact-a".to_owned(),
            generation: 19,
            supervisor_epoch: 7,
        }
    }

    #[test]
    fn decodes_valid_bounded_credential_batch() {
        let batch = decode_credential_bootstrap_batch(&mut valid_frame(), &expected()).unwrap();
        assert_eq!(batch.transaction_id, [0x11; 16]);
        assert_eq!(batch.challenge, [0x22; 32]);
        assert_eq!(batch.supervisor_epoch, 7);
        assert_eq!(batch.artifact_generation, 19);
        assert_eq!(batch.credentials.len(), 1);
    }

    #[test]
    fn rejects_epoch_and_generation_substitution() {
        let mut frame = valid_frame();
        // Header epoch begins after magic, version, transaction ID and challenge.
        let epoch_offset = 8 + 2 + 16 + 32;
        frame[epoch_offset + 7] = 8;
        assert_eq!(
            decode_credential_bootstrap_batch(&mut frame, &expected())
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn rejects_trailing_and_truncated_data() {
        let mut trailing = valid_frame();
        trailing.push(0);
        assert!(decode_credential_bootstrap_batch(&mut trailing, &expected()).is_err());
        let mut truncated = valid_frame();
        truncated.pop();
        assert!(decode_credential_bootstrap_batch(&mut truncated, &expected()).is_err());
    }

    #[test]
    fn rejects_zero_challenge_and_duplicate_key_id() {
        let mut zero_challenge = valid_frame();
        let challenge_offset = 8 + 2 + 16;
        zero_challenge[challenge_offset..challenge_offset + 32].fill(0);
        assert!(decode_credential_bootstrap_batch(&mut zero_challenge, &expected()).is_err());

        let mut duplicate = valid_frame();
        duplicate[8 + 2 + 16 + 32 + 8 + 8..8 + 2 + 16 + 32 + 8 + 8 + 2]
            .copy_from_slice(&2u16.to_be_bytes());
        let first_record = valid_frame();
        duplicate.extend_from_slice(&first_record[8 + 2 + 16 + 32 + 8 + 8 + 2..]);
        assert!(decode_credential_bootstrap_batch(&mut duplicate, &expected()).is_err());
    }

    #[test]
    fn rejects_unsupported_avcs_protocol_version() {
        let mut frame = valid_frame();
        // Protocol version follows session ID length+bytes and control revision.
        let protocol_version_offset = 8 + 2 + 16 + 32 + 8 + 8 + 2
            + 2 + "station-key-1".len()
            + 2 + "station-a".len()
            + 2 + "worker-a".len()
            + 2 + "driver-a".len()
            + 2 + "artifact-a".len()
            + 8
            + 2 + "session-a".len()
            + 8;
        frame[protocol_version_offset..protocol_version_offset + 2]
            .copy_from_slice(&2u16.to_be_bytes());
        assert!(decode_credential_bootstrap_batch(&mut frame, &expected()).is_err());
    }

    #[test]
    fn zeroizes_the_input_frame_on_success_and_failure() {
        let mut valid = valid_frame();
        decode_credential_bootstrap_batch(&mut valid, &expected()).unwrap();
        assert!(valid.iter().all(|byte| *byte == 0));

        let mut malformed = valid_frame();
        malformed.pop();
        assert!(decode_credential_bootstrap_batch(&mut malformed, &expected()).is_err());
        assert!(malformed.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn rejects_frame_and_scope_bounds() {
        let mut oversized = vec![0u8; MAX_BOOTSTRAP_FRAME_BYTES + 1];
        assert!(decode_credential_bootstrap_batch(&mut oversized, &expected()).is_err());
        let mut wrong_scope = expected();
        wrong_scope.generation = 20;
        assert_eq!(
            decode_credential_bootstrap_batch(&mut valid_frame(), &wrong_scope)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
