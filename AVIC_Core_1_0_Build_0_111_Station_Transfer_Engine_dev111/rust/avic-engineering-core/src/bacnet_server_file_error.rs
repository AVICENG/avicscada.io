//! Niagara FileHandler -> BACnet Atomic File service error mapping.
//!
//! The mappings below are taken from the extracted Niagara 4.7
//! FileHandler/BBacnetFileDescriptor bytecode. Internal Station fencing and
//! persistence failures deliberately remain internal: they must not be
//! misreported as a remote File Object error or acknowledged to the client.

use crate::bacnet_server_file::BacnetFileTransferError;

/// BACnet Error Class values used by Niagara's FileHandler responses.
pub const BACNET_ERROR_CLASS_OBJECT: u32 = 1;
pub const BACNET_ERROR_CLASS_SERVICES: u32 = 5;

/// BACnet Error Code values observed in Niagara's FileHandler bytecode.
pub const BACNET_ERROR_CODE_UNKNOWN_OBJECT: u32 = 31;
pub const BACNET_ERROR_CODE_DEVICE_FILE_IO: u32 = 5;
pub const BACNET_ERROR_CODE_FILE_ACCESS_METHOD_UNSUPPORTED: u32 = 10;
pub const BACNET_ERROR_CODE_INVALID_FILE_START_POSITION: u32 = 11;

/// Niagara rejects an AtomicReadFile count that exceeds signed Java int range.
pub const BACNET_REJECT_REASON_BUFFER_OVERFLOW: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetSimpleError {
    pub error_class: u32,
    pub error_code: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetAtomicFileFailure {
    /// Encode a BACnet SimpleError PDU with the exact class/code pair.
    SimpleError(BacnetSimpleError),
    /// Encode a BACnet Reject PDU, not an Error PDU.
    Reject { reason: u8 },
    /// A Rust Station fence/store failure. Do not send an ACK; the runtime
    /// must resolve the transaction or terminate the request as an internal
    /// server failure without exposing implementation details.
    StationCommitRequired,
}

pub const fn map_atomic_file_error(
    error: BacnetFileTransferError,
) -> BacnetAtomicFileFailure {
    use BacnetAtomicFileFailure::{Reject, SimpleError, StationCommitRequired};
    use BacnetFileTransferError as E;

    let pair = match error {
        E::UnknownFile => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_OBJECT,
            error_code: BACNET_ERROR_CODE_UNKNOWN_OBJECT,
        },
        E::AccessMethodMismatch => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_SERVICES,
            error_code: BACNET_ERROR_CODE_FILE_ACCESS_METHOD_UNSUPPORTED,
        },
        E::NegativeOffsetUnsupported | E::InvalidRange => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_SERVICES,
            error_code: BACNET_ERROR_CODE_INVALID_FILE_START_POSITION,
        },
        E::ReadOnly => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_SERVICES,
            error_code: BACNET_ERROR_CODE_DEVICE_FILE_IO,
        },
        E::TransferTooLarge => {
            return Reject {
                reason: BACNET_REJECT_REASON_BUFFER_OVERFLOW,
            };
        }
        E::InvalidDescriptor
        | E::StaleBinding
        | E::StaleContentRevision
        | E::InvalidSnapshot
        | E::RevisionExhausted => return StationCommitRequired,
    };
    SimpleError(pair)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niagara_file_handler_error_pairs_are_preserved() {
        assert_eq!(
            map_atomic_file_error(BacnetFileTransferError::UnknownFile),
            BacnetAtomicFileFailure::SimpleError(BacnetSimpleError {
                error_class: 1,
                error_code: 31,
            })
        );
        assert_eq!(
            map_atomic_file_error(BacnetFileTransferError::AccessMethodMismatch),
            BacnetAtomicFileFailure::SimpleError(BacnetSimpleError {
                error_class: 5,
                error_code: 10,
            })
        );
        assert_eq!(
            map_atomic_file_error(BacnetFileTransferError::NegativeOffsetUnsupported),
            BacnetAtomicFileFailure::SimpleError(BacnetSimpleError {
                error_class: 5,
                error_code: 11,
            })
        );
        assert_eq!(
            map_atomic_file_error(BacnetFileTransferError::InvalidRange),
            BacnetAtomicFileFailure::SimpleError(BacnetSimpleError {
                error_class: 5,
                error_code: 11,
            })
        );
        assert_eq!(
            map_atomic_file_error(BacnetFileTransferError::ReadOnly),
            BacnetAtomicFileFailure::SimpleError(BacnetSimpleError {
                error_class: 5,
                error_code: 5,
            })
        );
    }

    #[test]
    fn oversized_atomic_read_is_reject_not_simple_error() {
        assert_eq!(
            map_atomic_file_error(BacnetFileTransferError::TransferTooLarge),
            BacnetAtomicFileFailure::Reject { reason: 6 }
        );
    }

    #[test]
    fn stale_station_state_never_becomes_a_file_protocol_error() {
        for error in [
            BacnetFileTransferError::InvalidDescriptor,
            BacnetFileTransferError::StaleBinding,
            BacnetFileTransferError::StaleContentRevision,
            BacnetFileTransferError::InvalidSnapshot,
            BacnetFileTransferError::RevisionExhausted,
        ] {
            assert_eq!(
                map_atomic_file_error(error),
                BacnetAtomicFileFailure::StationCommitRequired
            );
        }
    }
}
