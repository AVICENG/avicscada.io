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

pub const fn map_atomic_file_error(error: BacnetFileTransferError) -> BacnetAtomicFileFailure {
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

/// Niagara BBacnetFileDescriptor WriteProperty error translation.
///
/// These pairs come from BBacnetFileDescriptor.writeProperty(int,int,byte[],int)
/// in the supplied Niagara 4.7 bacnet-rt.jar. Internal Station failures are
/// intentionally kept separate from protocol-visible BACnet errors.
pub const BACNET_ERROR_CLASS_DEVICE: u32 = 0;
pub const BACNET_ERROR_CLASS_PROPERTY: u32 = 2;
pub const BACNET_ERROR_CODE_VALUE_OUT_OF_RANGE: u32 = 37;
pub const BACNET_ERROR_CODE_WRITE_ACCESS_DENIED: u32 = 40;
pub const BACNET_ERROR_CODE_PROPERTY_IS_NOT_AN_ARRAY: u32 = 50;
pub const BACNET_ERROR_CODE_UNKNOWN_PROPERTY: u32 = 32;
pub const BACNET_ERROR_CODE_DEVICE_IO_ERROR: u32 = 25;
pub const BACNET_ERROR_CODE_FILE_NOT_FOUND: u32 = 1000;

pub fn map_file_write_property_error(
    error: crate::bacnet_server_write::BacnetServerWriteError,
) -> BacnetAtomicFileFailure {
    use crate::bacnet_server_write::BacnetServerWriteError as E;
    use BacnetAtomicFileFailure::SimpleError;

    let pair = match error {
        E::UnknownFileObject => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_OBJECT,
            error_code: BACNET_ERROR_CODE_FILE_NOT_FOUND,
        },
        E::ArrayIndexNotSupported => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_PROPERTY,
            error_code: BACNET_ERROR_CODE_PROPERTY_IS_NOT_AN_ARRAY,
        },
        E::FilePropertyNotWritable | E::FileReadOnly => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_PROPERTY,
            error_code: BACNET_ERROR_CODE_WRITE_ACCESS_DENIED,
        },
        E::InvalidFileValue => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_PROPERTY,
            error_code: BACNET_ERROR_CODE_VALUE_OUT_OF_RANGE,
        },
        E::UnknownFileProperty => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_PROPERTY,
            error_code: BACNET_ERROR_CODE_UNKNOWN_PROPERTY,
        },
        E::FileStoreIo => BacnetSimpleError {
            error_class: BACNET_ERROR_CLASS_DEVICE,
            error_code: BACNET_ERROR_CODE_DEVICE_IO_ERROR,
        },
        E::InvalidPrincipal
        | E::InvalidStationFence
        | E::TooManyProperties
        | E::UnsupportedProperty
        | E::AuthorizationDenied(_)
        | E::AuditUnavailable(_)
        | E::FileTransfer(_)
        | E::Server(_)
        | E::WriteMultipleItemFailed { .. } => {
            return BacnetAtomicFileFailure::StationCommitRequired;
        }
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
    fn niagara_file_write_property_error_pairs_are_preserved() {
        use crate::bacnet_server_write::BacnetServerWriteError as E;
        let cases = [
            (E::UnknownFileObject, 1, 1000),
            (E::ArrayIndexNotSupported, 2, 50),
            (E::FilePropertyNotWritable, 2, 40),
            (E::FileReadOnly, 2, 40),
            (E::InvalidFileValue, 2, 37),
            (E::UnknownFileProperty, 2, 32),
            (E::FileStoreIo, 0, 25),
        ];
        for (error, class, code) in cases {
            assert_eq!(
                map_file_write_property_error(error),
                BacnetAtomicFileFailure::SimpleError(BacnetSimpleError {
                    error_class: class,
                    error_code: code,
                })
            );
        }
    }

    #[test]
    fn authorization_and_station_failures_are_never_mapped_to_remote_file_errors() {
        use crate::bacnet_server_write::BacnetServerWriteError as E;
        for error in [
            E::InvalidPrincipal,
            E::InvalidStationFence,
            E::AuthorizationDenied("denied".into()),
            E::AuditUnavailable("audit offline".into()),
        ] {
            assert_eq!(
                map_file_write_property_error(error),
                BacnetAtomicFileFailure::StationCommitRequired
            );
        }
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
