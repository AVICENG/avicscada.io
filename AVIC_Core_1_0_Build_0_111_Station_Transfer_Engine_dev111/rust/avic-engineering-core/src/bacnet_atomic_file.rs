//! Rust-owned BACnet AtomicReadFile/AtomicWriteFile client transfer lifecycle.
//!
//! Niagara bacnet-rt declares ReadFileConfig and WriteFileConfig. This module
//! owns bounded transfer planning, cursor validation and ACK correlation.
//! The BACnet C worker remains responsible for APDU encoding/decoding and I/O;
//! Station file storage remains the only owner of local file bytes.
use serde::{Deserialize, Serialize};

pub const BACNET_ATOMIC_FILE_MAX_CHUNK_OCTETS: usize = 65_535;
pub const BACNET_ATOMIC_FILE_MAX_CHUNK_RECORDS: usize = 65_535;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetRemoteFileId {
    pub object_type: u16,
    pub instance: u32,
}

impl BacnetRemoteFileId {
    pub fn validate(self) -> Result<Self, BacnetAtomicFileError> {
        if self.object_type != 10 || self.instance > 4_194_302 {
            return Err(BacnetAtomicFileError::InvalidFileIdentity);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAtomicFileAccess {
    Stream {
        start_position: u32,
        chunk_octets: u32,
    },
    Record {
        start_record: u32,
        chunk_records: u32,
    },
}

impl BacnetAtomicFileAccess {
    pub fn validate(&self) -> Result<(), BacnetAtomicFileError> {
        match self {
            Self::Stream { chunk_octets, .. }
                if *chunk_octets == 0
                    || *chunk_octets as usize > BACNET_ATOMIC_FILE_MAX_CHUNK_OCTETS =>
            {
                Err(BacnetAtomicFileError::InvalidChunkSize)
            }
            Self::Record { chunk_records, .. }
                if *chunk_records == 0
                    || *chunk_records as usize > BACNET_ATOMIC_FILE_MAX_CHUNK_RECORDS =>
            {
                Err(BacnetAtomicFileError::InvalidChunkSize)
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetReadFileConfig {
    pub file: BacnetRemoteFileId,
    pub access: BacnetAtomicFileAccess,
    pub maximum_total_octets: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWriteFileConfig {
    pub file: BacnetRemoteFileId,
    pub access: BacnetAtomicFileAccess,
    pub maximum_total_octets: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAtomicReadRequest {
    Stream {
        file: BacnetRemoteFileId,
        start_position: u32,
        requested_octet_count: u32,
    },
    Record {
        file: BacnetRemoteFileId,
        start_record: u32,
        requested_record_count: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAtomicReadAck {
    Stream {
        file_start_position: u32,
        file_data: Vec<u8>,
        end_of_file: bool,
    },
    Record {
        file_start_record: u32,
        file_record_data: Vec<Vec<u8>>,
        end_of_file: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAtomicWriteRequest {
    Stream {
        file: BacnetRemoteFileId,
        start_position: u32,
        file_data: Vec<u8>,
    },
    Record {
        file: BacnetRemoteFileId,
        start_record: u32,
        file_record_data: Vec<Vec<u8>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAtomicWriteAck {
    Stream { file_start_position: u32 },
    Record { file_start_record: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAtomicReadCursor {
    pub config: BacnetReadFileConfig,
    pub next_position: u32,
    pub transferred_octets: u64,
    pub completed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAtomicWriteCursor {
    pub config: BacnetWriteFileConfig,
    pub next_position: u32,
    pub acknowledged_octets: u64,
    pub completed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAtomicFileError {
    InvalidFileIdentity,
    InvalidChunkSize,
    InvalidConfiguration,
    TransferAlreadyComplete,
    AccessMethodMismatch,
    AckOffsetMismatch,
    AckExceedsRequestedChunk,
    EmptyNonFinalAck,
    TransferLimitExceeded,
    OffsetOverflow,
}

impl BacnetReadFileConfig {
    pub fn validate(&self) -> Result<(), BacnetAtomicFileError> {
        self.file.validate()?;
        self.access.validate()?;
        if self.maximum_total_octets == 0 {
            return Err(BacnetAtomicFileError::InvalidConfiguration);
        }
        Ok(())
    }
    pub fn begin(self) -> Result<BacnetAtomicReadCursor, BacnetAtomicFileError> {
        self.validate()?;
        let next_position = match self.access {
            BacnetAtomicFileAccess::Stream { start_position, .. } => start_position,
            BacnetAtomicFileAccess::Record { start_record, .. } => start_record,
        };
        Ok(BacnetAtomicReadCursor {
            config: self,
            next_position,
            transferred_octets: 0,
            completed: false,
        })
    }
}

impl BacnetAtomicReadCursor {
    pub fn next_request(&self) -> Result<BacnetAtomicReadRequest, BacnetAtomicFileError> {
        if self.completed {
            return Err(BacnetAtomicFileError::TransferAlreadyComplete);
        }
        match self.config.access {
            BacnetAtomicFileAccess::Stream { chunk_octets, .. } => {
                let remaining = self
                    .config
                    .maximum_total_octets
                    .saturating_sub(self.transferred_octets);
                if remaining == 0 {
                    return Err(BacnetAtomicFileError::TransferLimitExceeded);
                }
                let requested = u32::try_from(remaining.min(u64::from(chunk_octets)))
                    .map_err(|_| BacnetAtomicFileError::TransferLimitExceeded)?;
                Ok(BacnetAtomicReadRequest::Stream {
                    file: self.config.file,
                    start_position: self.next_position,
                    requested_octet_count: requested,
                })
            }
            BacnetAtomicFileAccess::Record { chunk_records, .. } => {
                Ok(BacnetAtomicReadRequest::Record {
                    file: self.config.file,
                    start_record: self.next_position,
                    requested_record_count: chunk_records,
                })
            }
        }
    }

    /// Accept only the ACK corresponding to the current cursor. A duplicate,
    /// skipped, oversized or zero-progress non-final response is rejected.
    pub fn accept_ack(&mut self, ack: BacnetAtomicReadAck) -> Result<bool, BacnetAtomicFileError> {
        if self.completed {
            return Err(BacnetAtomicFileError::TransferAlreadyComplete);
        }
        let (start, octets, next, eof) = match (self.config.access, ack) {
            (
                BacnetAtomicFileAccess::Stream { chunk_octets, .. },
                BacnetAtomicReadAck::Stream {
                    file_start_position,
                    file_data,
                    end_of_file,
                },
            ) => {
                if file_data.len() > chunk_octets as usize {
                    return Err(BacnetAtomicFileError::AckExceedsRequestedChunk);
                }
                let len = u64::try_from(file_data.len())
                    .map_err(|_| BacnetAtomicFileError::TransferLimitExceeded)?;
                let next = file_start_position
                    .checked_add(
                        u32::try_from(file_data.len())
                            .map_err(|_| BacnetAtomicFileError::OffsetOverflow)?,
                    )
                    .ok_or(BacnetAtomicFileError::OffsetOverflow)?;
                (file_start_position, len, next, end_of_file)
            }
            (
                BacnetAtomicFileAccess::Record { chunk_records, .. },
                BacnetAtomicReadAck::Record {
                    file_start_record,
                    file_record_data,
                    end_of_file,
                },
            ) => {
                if file_record_data.len() > chunk_records as usize {
                    return Err(BacnetAtomicFileError::AckExceedsRequestedChunk);
                }
                let len = file_record_data
                    .iter()
                    .try_fold(0u64, |sum, record| sum.checked_add(record.len() as u64))
                    .ok_or(BacnetAtomicFileError::TransferLimitExceeded)?;
                let next = file_start_record
                    .checked_add(
                        u32::try_from(file_record_data.len())
                            .map_err(|_| BacnetAtomicFileError::OffsetOverflow)?,
                    )
                    .ok_or(BacnetAtomicFileError::OffsetOverflow)?;
                (file_start_record, len, next, end_of_file)
            }
            _ => return Err(BacnetAtomicFileError::AccessMethodMismatch),
        };
        if start != self.next_position {
            return Err(BacnetAtomicFileError::AckOffsetMismatch);
        }
        if octets == 0 && !eof {
            return Err(BacnetAtomicFileError::EmptyNonFinalAck);
        }
        let total = self
            .transferred_octets
            .checked_add(octets)
            .ok_or(BacnetAtomicFileError::TransferLimitExceeded)?;
        if total > self.config.maximum_total_octets {
            return Err(BacnetAtomicFileError::TransferLimitExceeded);
        }
        self.transferred_octets = total;
        self.next_position = next;
        self.completed = eof;
        Ok(eof)
    }
}

impl BacnetWriteFileConfig {
    pub fn begin(self) -> Result<BacnetAtomicWriteCursor, BacnetAtomicFileError> {
        self.validate()?;
        let next_position = match self.access {
            BacnetAtomicFileAccess::Stream { start_position, .. } => start_position,
            BacnetAtomicFileAccess::Record { start_record, .. } => start_record,
        };
        Ok(BacnetAtomicWriteCursor {
            config: self,
            next_position,
            acknowledged_octets: 0,
            completed: false,
        })
    }
}

impl BacnetAtomicWriteCursor {
    /// Correlate the AtomicWriteFile ACK with the exact chunk just sent.
    /// The caller supplies the payload length from its persisted in-flight
    /// request; a mismatched offset cannot advance the Station transfer.
    pub fn accept_ack(
        &mut self,
        ack: BacnetAtomicWriteAck,
        acknowledged_octets: u64,
        acknowledged_units: u32,
        final_chunk: bool,
    ) -> Result<bool, BacnetAtomicFileError> {
        if self.completed {
            return Err(BacnetAtomicFileError::TransferAlreadyComplete);
        }
        let start = match (self.config.access, ack) {
            (
                BacnetAtomicFileAccess::Stream { .. },
                BacnetAtomicWriteAck::Stream {
                    file_start_position,
                },
            ) => file_start_position,
            (
                BacnetAtomicFileAccess::Record { .. },
                BacnetAtomicWriteAck::Record { file_start_record },
            ) => file_start_record,
            _ => return Err(BacnetAtomicFileError::AccessMethodMismatch),
        };
        if start != self.next_position {
            return Err(BacnetAtomicFileError::AckOffsetMismatch);
        }
        if (acknowledged_octets == 0 || acknowledged_units == 0) && !final_chunk {
            return Err(BacnetAtomicFileError::EmptyNonFinalAck);
        }
        let maximum_units = match self.config.access {
            BacnetAtomicFileAccess::Stream { chunk_octets, .. } => {
                if acknowledged_units as u64 != acknowledged_octets {
                    return Err(BacnetAtomicFileError::AckExceedsRequestedChunk);
                }
                chunk_octets
            }
            BacnetAtomicFileAccess::Record { chunk_records, .. } => chunk_records,
        };
        if acknowledged_units > maximum_units {
            return Err(BacnetAtomicFileError::AckExceedsRequestedChunk);
        }
        let total = self
            .acknowledged_octets
            .checked_add(acknowledged_octets)
            .ok_or(BacnetAtomicFileError::TransferLimitExceeded)?;
        if total > self.config.maximum_total_octets {
            return Err(BacnetAtomicFileError::TransferLimitExceeded);
        }
        let next = self
            .next_position
            .checked_add(acknowledged_units)
            .ok_or(BacnetAtomicFileError::OffsetOverflow)?;
        self.acknowledged_octets = total;
        self.next_position = next;
        self.completed = final_chunk;
        Ok(self.completed)
    }
}

impl BacnetWriteFileConfig {
    pub fn validate(&self) -> Result<(), BacnetAtomicFileError> {
        self.file.validate()?;
        self.access.validate()?;
        if self.maximum_total_octets == 0 {
            return Err(BacnetAtomicFileError::InvalidConfiguration);
        }
        Ok(())
    }

    pub fn plan_stream_chunks(
        &self,
        bytes: &[u8],
    ) -> Result<Vec<BacnetAtomicWriteRequest>, BacnetAtomicFileError> {
        self.validate()?;
        if bytes.len() as u64 > self.maximum_total_octets {
            return Err(BacnetAtomicFileError::TransferLimitExceeded);
        }
        let BacnetAtomicFileAccess::Stream {
            start_position,
            chunk_octets,
        } = self.access
        else {
            return Err(BacnetAtomicFileError::AccessMethodMismatch);
        };
        let chunk = chunk_octets as usize;
        let mut requests = Vec::new();
        for (index, part) in bytes.chunks(chunk).enumerate() {
            let offset = u32::try_from(
                index
                    .checked_mul(chunk)
                    .ok_or(BacnetAtomicFileError::OffsetOverflow)?,
            )
            .ok()
            .and_then(|value| start_position.checked_add(value))
            .ok_or(BacnetAtomicFileError::OffsetOverflow)?;
            requests.push(BacnetAtomicWriteRequest::Stream {
                file: self.file,
                start_position: offset,
                file_data: part.to_vec(),
            });
        }
        Ok(requests)
    }

    pub fn plan_record_chunks(
        &self,
        records: &[Vec<u8>],
    ) -> Result<Vec<BacnetAtomicWriteRequest>, BacnetAtomicFileError> {
        self.validate()?;
        let BacnetAtomicFileAccess::Record {
            start_record,
            chunk_records,
        } = self.access
        else {
            return Err(BacnetAtomicFileError::AccessMethodMismatch);
        };
        let total = records
            .iter()
            .try_fold(0u64, |sum, record| sum.checked_add(record.len() as u64))
            .ok_or(BacnetAtomicFileError::TransferLimitExceeded)?;
        if total > self.maximum_total_octets {
            return Err(BacnetAtomicFileError::TransferLimitExceeded);
        }
        let chunk = chunk_records as usize;
        let mut requests = Vec::new();
        for (index, part) in records.chunks(chunk).enumerate() {
            let offset = u32::try_from(
                index
                    .checked_mul(chunk)
                    .ok_or(BacnetAtomicFileError::OffsetOverflow)?,
            )
            .ok()
            .and_then(|value| start_record.checked_add(value))
            .ok_or(BacnetAtomicFileError::OffsetOverflow)?;
            requests.push(BacnetAtomicWriteRequest::Record {
                file: self.file,
                start_record: offset,
                file_record_data: part.to_vec(),
            });
        }
        Ok(requests)
    }
}
