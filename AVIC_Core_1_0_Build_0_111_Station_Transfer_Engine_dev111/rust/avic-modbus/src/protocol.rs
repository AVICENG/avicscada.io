//! Modbus wire contracts recovered from Niagara Modbus message classes.

use core::fmt;

/// Niagara Modbus message constants.
pub mod constants {
    pub const READ_COIL_STATUS: u8 = 1;
    pub const READ_INPUT_STATUS: u8 = 2;
    pub const READ_HOLDING_REGISTER: u8 = 3;
    pub const READ_INPUT_REGISTER: u8 = 4;
    pub const FORCE_SINGLE_COIL: u8 = 5;
    pub const PRESET_SINGLE_REGISTER: u8 = 6;
    pub const READ_EXCEPTION_STATUS: u8 = 7;
    pub const FORCE_MULTIPLE_COILS: u8 = 15;
    pub const PRESET_MULTIPLE_REGISTER: u8 = 16;
    pub const READ_FILE_RECORD: u8 = 20;
    pub const WRITE_FILE_RECORD: u8 = 21;
    pub const WRITE_READ_REGISTER: u8 = 23;
    pub const ERROR_FUNCTION: u8 = 128;

    pub const MAX_WRITE_DATA_SIZE: usize = 16;
    pub const MAX_READ_DATA_SIZE: usize = 255;
    pub const MESSAGE_TIMEOUT_MS: u64 = 15_000;
    pub const PACKET_LENGTH: usize = 1024;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMode {
    Ascii,
    Rtu,
    Tcp,
}

impl TransportMode {
    /// Niagara ModbusMessage comType values: ASCII=0, RTU=1, TCP=2.
    pub const fn niagara_com_type(self) -> i32 {
        match self {
            Self::Ascii => 0,
            Self::Rtu => 1,
            Self::Tcp => 2,
        }
    }

    pub const fn from_niagara_com_type(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Ascii),
            1 => Some(Self::Rtu),
            2 => Some(Self::Tcp),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    InvalidAsciiFrame,
    InvalidHexDigit(u8),
    InvalidLrc,
    InvalidCrc,
    FrameTooShort,
    UnsupportedResponseFunction(u8),
    WriteDataTooShort {
        function_code: u8,
        required: usize,
        actual: usize,
    },
    InvalidFunctionQuantity { function_code: u8, quantity: u16, maximum: u16 },
    WriteDataLengthMismatch { expected: usize, actual: usize },
    InvalidMbapProtocolId(u16),
    InvalidMbapLength { declared: usize, actual: usize },
    TransactionIdMismatch { expected: u16, actual: u16 },
    UnitIdMismatch { expected: u8, actual: u8 },
    FunctionCodeMismatch { expected: u8, actual: u8 },
    InvalidByteCount { declared: usize, actual: usize },
    ModbusException { function_code: u8, exception_code: u8 },
    WriteEchoMismatch { field: String, expected: u16, actual: u16 },
    InvalidFileRecordLength { record_length: u16, maximum: u16 },
    FileRecordDataLengthMismatch { expected: usize, actual: usize },
    FileRecordResponseMismatch,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAsciiFrame => write!(f, "invalid Modbus ASCII frame"),
            Self::InvalidHexDigit(byte) => write!(f, "invalid ASCII hex digit 0x{byte:02x}"),
            Self::InvalidLrc => write!(f, "Modbus ASCII LRC mismatch"),
            Self::InvalidCrc => write!(f, "Modbus RTU CRC mismatch"),
            Self::FrameTooShort => write!(f, "Modbus frame is too short"),
            Self::UnsupportedResponseFunction(code) => {
                write!(f, "unsupported Modbus response function {code}")
            }
            Self::WriteDataTooShort {
                function_code,
                required,
                actual,
            } => write!(
                f,
                "function {function_code} requires {required} data bytes, got {actual}"
            ),
            Self::InvalidFunctionQuantity { function_code, quantity, maximum } => write!(f, "function {function_code} quantity {quantity} is outside 1..={maximum}"),
            Self::WriteDataLengthMismatch { expected, actual } => write!(f, "Modbus write data requires {expected} bytes, got {actual}"),
            Self::InvalidMbapProtocolId(value) => write!(f, "invalid Modbus TCP protocol id {value}"),
            Self::InvalidMbapLength { declared, actual } => write!(f, "Modbus TCP MBAP length {declared} does not match payload length {actual}"),
            Self::TransactionIdMismatch { expected, actual } => write!(f, "Modbus TCP transaction id mismatch: expected {expected}, got {actual}"),
            Self::UnitIdMismatch { expected, actual } => write!(f, "Modbus unit id mismatch: expected {expected}, got {actual}"),
            Self::FunctionCodeMismatch { expected, actual } => write!(f, "Modbus function code mismatch: expected {expected}, got {actual}"),
            Self::InvalidByteCount { declared, actual } => write!(f, "Modbus byte count {declared} does not match {actual} data bytes"),
            Self::ModbusException { function_code, exception_code } => write!(f, "Modbus exception {exception_code} for function {function_code}"),
            Self::WriteEchoMismatch { field, expected, actual } => write!(f, "Modbus write echo {field} mismatch: expected {expected}, got {actual}"),
            Self::InvalidFileRecordLength { record_length, maximum } => write!(f, "Modbus file record length {record_length} is outside 1..={maximum}"),
            Self::FileRecordDataLengthMismatch { expected, actual } => write!(f, "Modbus file record data requires {expected} bytes, got {actual}"),
            Self::FileRecordResponseMismatch => write!(f, "Modbus file record response does not echo the requested record"),
        }
    }
}

impl std::error::Error for WireError {}

/// Niagara ModbusReadRequest's common six-byte PDU body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadRequest {
    pub unit_id: u8,
    pub function_code: u8,
    pub start_address: u16,
    pub quantity: u16,
}

impl ReadRequest {
    pub const fn new(unit_id: u8, function_code: u8, start_address: u16, quantity: u16) -> Self {
        Self {
            unit_id,
            function_code,
            start_address,
            quantity,
        }
    }

    /// Exact ModbusMessage.getResponseMsgSize() RTU response size from
    /// Niagara bytecode, including unit/function/byte-count and CRC.
    pub fn rtu_response_size(self) -> usize {
        match self.function_code {
            constants::READ_COIL_STATUS | constants::READ_INPUT_STATUS =>
                5 + usize::from(self.quantity).div_ceil(8),
            constants::READ_HOLDING_REGISTER | constants::READ_INPUT_REGISTER | constants::WRITE_READ_REGISTER =>
                5 + usize::from(self.quantity) * 2,
            constants::READ_EXCEPTION_STATUS => 4 + usize::from(self.quantity),
            _ => 5,
        }
    }

    fn rtu_ascii_payload(self) -> [u8; 6] {
        let start = self.start_address.to_be_bytes();
        let quantity = self.quantity.to_be_bytes();
        [
            self.unit_id,
            self.function_code,
            start[0],
            start[1],
            quantity[0],
            quantity[1],
        ]
    }

    /// Emits the same RTU request layout as Niagara ModbusReadRequest.writeRtu().
    pub fn encode_rtu(self) -> Vec<u8> {
        let mut frame = self.rtu_ascii_payload().to_vec();
        let crc = niagara_crc_value(&frame);
        frame.push((crc >> 8) as u8);
        frame.push(crc as u8);
        frame
    }

    /// Emits colon + uppercase hexadecimal + LRC + CRLF, as Niagara's
    /// ModbusOutputStream.toAsciiHexByteArray().
    pub fn encode_ascii(self) -> Vec<u8> {
        let mut payload = self.rtu_ascii_payload().to_vec();
        payload.push(calc_lrc(&payload));
        let mut frame = Vec::with_capacity(1 + payload.len() * 2 + 2);
        frame.push(b':');
        for byte in payload {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            frame.push(HEX[(byte >> 4) as usize]);
            frame.push(HEX[(byte & 0x0f) as usize]);
        }
        frame.extend_from_slice(b"\r\n");
        frame
    }

    /// Emits the 12-byte MBAP + PDU request used by Niagara's TCP writer.
    pub fn encode_tcp(self, transaction_id: u16) -> [u8; 12] {
        let transaction = transaction_id.to_be_bytes();
        let start = self.start_address.to_be_bytes();
        let quantity = self.quantity.to_be_bytes();
        [
            transaction[0],
            transaction[1],
            0,
            0,
            0,
            6,
            self.unit_id,
            self.function_code,
            start[0],
            start[1],
            quantity[0],
            quantity[1],
        ]
    }

    pub fn encode(self, mode: TransportMode, transaction_id: u16) -> Vec<u8> {
        match mode {
            TransportMode::Ascii => self.encode_ascii(),
            TransportMode::Rtu => self.encode_rtu(),
            TransportMode::Tcp => self.encode_tcp(transaction_id).to_vec(),
        }
    }
}

/// Niagara ModbusWriteRequest's function-specific write payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRequest {
    pub unit_id: u8,
    pub function_code: u8,
    pub start_address: u16,
    pub quantity: u16,
    pub data: Vec<u8>,
}

impl WriteRequest {
    pub fn new(
        unit_id: u8,
        function_code: u8,
        start_address: u16,
        quantity: u16,
        data: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            unit_id,
            function_code,
            start_address,
            quantity,
            data: data.into(),
        }
    }

    /// Exact Niagara ModbusMessage.getResponseMsgSize() for write echoes.
    pub fn rtu_response_size(&self) -> usize {
        match self.function_code {
            constants::FORCE_SINGLE_COIL | constants::PRESET_SINGLE_REGISTER
            | constants::FORCE_MULTIPLE_COILS | constants::PRESET_MULTIPLE_REGISTER => 8,
            _ => 5,
        }
    }

    /// Builds the unit/function/address/data bytes used by RTU and ASCII.
    pub fn encode_payload(&self) -> Result<Vec<u8>, WireError> {
        let mut payload = Vec::with_capacity(7 + self.data.len());
        payload.push(self.unit_id);
        payload.push(self.function_code);
        payload.extend_from_slice(&self.start_address.to_be_bytes());
        match self.function_code {
            constants::FORCE_SINGLE_COIL | constants::PRESET_SINGLE_REGISTER => {
                if self.data.len() < 2 {
                    return Err(WireError::WriteDataTooShort {
                        function_code: self.function_code,
                        required: 2,
                        actual: self.data.len(),
                    });
                }
                payload.extend_from_slice(&self.data[..2]);
            }
            constants::FORCE_MULTIPLE_COILS | constants::PRESET_MULTIPLE_REGISTER => {
                payload.extend_from_slice(&self.quantity.to_be_bytes());
                payload.push(self.data.len() as u8);
                payload.extend_from_slice(&self.data);
            }
            _ => {}
        }
        Ok(payload)
    }

    pub fn encode_rtu(&self) -> Result<Vec<u8>, WireError> {
        let mut frame = self.encode_payload()?;
        let crc = niagara_crc_value(&frame);
        frame.push((crc >> 8) as u8);
        frame.push(crc as u8);
        Ok(frame)
    }

    pub fn encode_ascii(&self) -> Result<Vec<u8>, WireError> {
        let mut payload = self.encode_payload()?;
        payload.push(calc_lrc(&payload));
        let mut frame = Vec::with_capacity(1 + payload.len() * 2 + 2);
        frame.push(b':');
        for byte in payload {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            frame.push(HEX[(byte >> 4) as usize]);
            frame.push(HEX[(byte & 0x0f) as usize]);
        }
        frame.extend_from_slice(b"\r\n");
        Ok(frame)
    }

    pub fn encode_tcp(&self, transaction_id: u16) -> Result<Vec<u8>, WireError> {
        let payload = self.encode_payload()?;
        let length = payload.len() as u16;
        let mut frame = Vec::with_capacity(6 + payload.len());
        frame.extend_from_slice(&transaction_id.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(&payload);
        Ok(frame)
    }

    pub fn encode(
        &self,
        mode: TransportMode,
        transaction_id: u16,
    ) -> Result<Vec<u8>, WireError> {
        match mode {
            TransportMode::Ascii => self.encode_ascii(),
            TransportMode::Rtu => self.encode_rtu(),
            TransportMode::Tcp => self.encode_tcp(transaction_id),
        }
    }
}


/// Niagara ModbusFC23Request: atomic write-multiple-registers followed by
/// read-registers in one protocol transaction. Read and write ranges are independent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteReadRequest {
    pub unit_id: u8,
    pub read_start_address: u16,
    pub read_quantity: u16,
    pub write_start_address: u16,
    pub write_quantity: u16,
    pub write_data: Vec<u8>,
}

impl WriteReadRequest {
    pub fn new(unit_id: u8, read_start_address: u16, read_quantity: u16,
        write_start_address: u16, write_quantity: u16, write_data: impl Into<Vec<u8>>) -> Self {
        Self { unit_id, read_start_address, read_quantity, write_start_address,
            write_quantity, write_data: write_data.into() }
    }

    fn encode_payload(&self) -> Result<Vec<u8>, WireError> {
        if self.read_quantity == 0 || self.read_quantity > 125 {
            return Err(WireError::InvalidFunctionQuantity { function_code: 23,
                quantity: self.read_quantity, maximum: 125 });
        }
        if self.write_quantity == 0 || self.write_quantity > 121 {
            return Err(WireError::InvalidFunctionQuantity { function_code: 23,
                quantity: self.write_quantity, maximum: 121 });
        }
        let expected = usize::from(self.write_quantity) * 2;
        if self.write_data.len() != expected {
            return Err(WireError::WriteDataLengthMismatch { expected, actual: self.write_data.len() });
        }
        let mut payload = Vec::with_capacity(11 + expected);
        payload.push(self.unit_id);
        payload.push(constants::WRITE_READ_REGISTER);
        payload.extend_from_slice(&self.read_start_address.to_be_bytes());
        payload.extend_from_slice(&self.read_quantity.to_be_bytes());
        payload.extend_from_slice(&self.write_start_address.to_be_bytes());
        payload.extend_from_slice(&self.write_quantity.to_be_bytes());
        payload.push(expected as u8);
        payload.extend_from_slice(&self.write_data);
        Ok(payload)
    }

    pub fn response_request(&self) -> ReadRequest {
        ReadRequest::new(self.unit_id, constants::WRITE_READ_REGISTER,
            self.read_start_address, self.read_quantity)
    }
    pub fn rtu_response_size(&self) -> usize { self.response_request().rtu_response_size() }

    pub fn encode_rtu(&self) -> Result<Vec<u8>, WireError> {
        let mut frame = self.encode_payload()?;
        let crc = niagara_crc_value(&frame);
        frame.push((crc >> 8) as u8);
        frame.push(crc as u8);
        Ok(frame)
    }
    pub fn encode_ascii(&self) -> Result<Vec<u8>, WireError> {
        let mut payload = self.encode_payload()?;
        payload.push(calc_lrc(&payload));
        let mut frame = Vec::with_capacity(1 + payload.len() * 2 + 2);
        frame.push(b':');
        for byte in payload {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            frame.push(HEX[(byte >> 4) as usize]);
            frame.push(HEX[(byte & 0x0f) as usize]);
        }
        frame.extend_from_slice(b"\r\n");
        Ok(frame)
    }
    pub fn encode_tcp(&self, transaction_id: u16) -> Result<Vec<u8>, WireError> {
        let payload = self.encode_payload()?;
        let mut frame = Vec::with_capacity(6 + payload.len());
        frame.extend_from_slice(&transaction_id.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        frame.extend_from_slice(&payload);
        Ok(frame)
    }
    pub fn encode(&self, mode: TransportMode, transaction_id: u16) -> Result<Vec<u8>, WireError> {
        match mode {
            TransportMode::Ascii => self.encode_ascii(),
            TransportMode::Rtu => self.encode_rtu(),
            TransportMode::Tcp => self.encode_tcp(transaction_id),
        }
    }
}

/// Niagara ModbusReadFileRequest (FC20), reconstructed from the supplied
/// modbusCore-rt.jar bytecode. The Java class emits one reference-type-6
/// subrequest: file number, starting record and record length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRecordReadRequest {
    pub unit_id: u8,
    pub file_number: u16,
    pub start_record: u16,
    pub record_length: u16,
}
impl FileRecordReadRequest {
    pub fn validate(&self) -> Result<(), WireError> {
        if self.record_length == 0 || self.record_length > 125 {
            return Err(WireError::InvalidFileRecordLength { record_length: self.record_length, maximum: 125 });
        }
        Ok(())
    }
    pub fn encode_payload(&self) -> Result<Vec<u8>, WireError> {
        self.validate()?;
        let mut payload = Vec::with_capacity(10);
        payload.extend_from_slice(&[
            self.unit_id, constants::READ_FILE_RECORD, 7, 6,
        ]);
        payload.extend_from_slice(&self.file_number.to_be_bytes());
        payload.extend_from_slice(&self.start_record.to_be_bytes());
        payload.extend_from_slice(&self.record_length.to_be_bytes());
        Ok(payload)
    }
    pub fn rtu_response_size(&self) -> Result<usize, WireError> {
        self.validate()?;
        Ok(7 + usize::from(self.record_length) * 2)
    }
    pub fn encode_rtu(&self) -> Result<Vec<u8>, WireError> {
        let mut frame = self.encode_payload()?;
        let crc = niagara_crc_value(&frame);
        frame.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
        Ok(frame)
    }
    pub fn encode_ascii(&self) -> Result<Vec<u8>, WireError> {
        encode_modbus_ascii(&self.encode_payload()?)
    }
    pub fn encode_tcp(&self, transaction_id: u16) -> Result<Vec<u8>, WireError> {
        encode_modbus_tcp(&self.encode_payload()?, transaction_id)
    }
    pub fn encode(&self, mode: TransportMode, transaction_id: u16) -> Result<Vec<u8>, WireError> {
        match mode {
            TransportMode::Rtu => self.encode_rtu(),
            TransportMode::Ascii => self.encode_ascii(),
            TransportMode::Tcp => self.encode_tcp(transaction_id),
        }
    }
    /// Validate FC20 reference type, subrecord byte count and exact response
    /// length against the original request before exposing record bytes.
    pub fn decode_response_payload(&self, payload: &[u8]) -> Result<DecodedResponse, WireError> {
        self.validate()?;
        if payload.len() < 2 { return Err(WireError::FrameTooShort); }
        if payload[0] != self.unit_id {
            return Err(WireError::UnitIdMismatch { expected: self.unit_id, actual: payload[0] });
        }
        if payload[1] == (constants::READ_FILE_RECORD | constants::ERROR_FUNCTION) {
            if payload.len() != 3 { return Err(WireError::FrameTooShort); }
            return Ok(DecodedResponse::Exception { function_code: constants::READ_FILE_RECORD, exception_code: payload[2] });
        }
        if payload[1] != constants::READ_FILE_RECORD {
            return Err(WireError::FunctionCodeMismatch { expected: constants::READ_FILE_RECORD, actual: payload[1] });
        }
        if payload.len() < 5 { return Err(WireError::FrameTooShort); }
        let declared = usize::from(payload[2]);
        if declared != payload.len() - 3 {
            return Err(WireError::InvalidByteCount { declared, actual: payload.len() - 3 });
        }
        let expected_data = usize::from(self.record_length) * 2;
        if declared != expected_data + 2 || payload[3] != 6 || usize::from(payload[4]) != expected_data {
            return Err(WireError::FileRecordResponseMismatch);
        }
        Ok(DecodedResponse::FileRecord { function_code: constants::READ_FILE_RECORD, data: payload[5..].to_vec() })
    }

    pub fn decode_rtu_response(&self, frame: &[u8]) -> Result<DecodedResponse, WireError> {
        if frame.len() < 5 { return Err(WireError::FrameTooShort); }
        if !verify_crc(frame) { return Err(WireError::InvalidCrc); }
        self.decode_response_payload(&frame[..frame.len() - 2])
    }

    pub fn decode_ascii_response(&self, frame: &[u8]) -> Result<DecodedResponse, WireError> {
        let payload = decode_ascii_frame(frame)?;
        self.decode_response_payload(&payload)
    }
}

/// Niagara ModbusWriteFileRequest (FC21). Its byte slice is the selected
/// inclusive startIdx..=endIdx portion of the component's inputData.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecordWriteRequest {
    pub unit_id: u8,
    pub file_number: u16,
    pub start_record: u16,
    pub record_length: u16,
    pub data: Vec<u8>,
}
impl FileRecordWriteRequest {
    pub fn validate(&self) -> Result<(), WireError> {
        if self.record_length == 0 || self.record_length > 122 {
            return Err(WireError::InvalidFileRecordLength { record_length: self.record_length, maximum: 122 });
        }
        let expected = usize::from(self.record_length) * 2;
        if self.data.len() != expected {
            return Err(WireError::FileRecordDataLengthMismatch { expected, actual: self.data.len() });
        }
        Ok(())
    }
    pub fn encode_payload(&self) -> Result<Vec<u8>, WireError> {
        self.validate()?;
        let subrequest_bytes = 7 + self.data.len();
        let mut payload = Vec::with_capacity(3 + subrequest_bytes);
        payload.extend_from_slice(&[self.unit_id, constants::WRITE_FILE_RECORD, subrequest_bytes as u8, 6]);
        payload.extend_from_slice(&self.file_number.to_be_bytes());
        payload.extend_from_slice(&self.start_record.to_be_bytes());
        payload.extend_from_slice(&self.record_length.to_be_bytes());
        payload.extend_from_slice(&self.data);
        Ok(payload)
    }
    pub fn rtu_response_size(&self) -> Result<usize, WireError> {
        self.validate()?;
        Ok(12 + self.data.len())
    }
    pub fn encode_rtu(&self) -> Result<Vec<u8>, WireError> {
        let mut frame = self.encode_payload()?;
        let crc = niagara_crc_value(&frame);
        frame.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
        Ok(frame)
    }
    pub fn encode_ascii(&self) -> Result<Vec<u8>, WireError> {
        encode_modbus_ascii(&self.encode_payload()?)
    }
    pub fn encode_tcp(&self, transaction_id: u16) -> Result<Vec<u8>, WireError> {
        encode_modbus_tcp(&self.encode_payload()?, transaction_id)
    }
    pub fn encode(&self, mode: TransportMode, transaction_id: u16) -> Result<Vec<u8>, WireError> {
        match mode {
            TransportMode::Rtu => self.encode_rtu(),
            TransportMode::Ascii => self.encode_ascii(),
            TransportMode::Tcp => self.encode_tcp(transaction_id),
        }
    }
    /// FC21 response must echo the complete reference/file/range/data body.
    pub fn decode_response_payload(&self, payload: &[u8]) -> Result<DecodedResponse, WireError> {
        let expected = self.encode_payload()?;
        if payload.len() >= 3 && payload[0] == self.unit_id
            && payload[1] == (constants::WRITE_FILE_RECORD | constants::ERROR_FUNCTION)
        {
            if payload.len() != 3 { return Err(WireError::FrameTooShort); }
            return Ok(DecodedResponse::Exception { function_code: constants::WRITE_FILE_RECORD, exception_code: payload[2] });
        }
        if payload != expected.as_slice() { return Err(WireError::FileRecordResponseMismatch); }
        Ok(DecodedResponse::FileRecord { function_code: constants::WRITE_FILE_RECORD, data: payload[3..].to_vec() })
    }

    pub fn decode_rtu_response(&self, frame: &[u8]) -> Result<DecodedResponse, WireError> {
        if frame.len() < 5 { return Err(WireError::FrameTooShort); }
        if !verify_crc(frame) { return Err(WireError::InvalidCrc); }
        self.decode_response_payload(&frame[..frame.len() - 2])
    }

    pub fn decode_ascii_response(&self, frame: &[u8]) -> Result<DecodedResponse, WireError> {
        let payload = decode_ascii_frame(frame)?;
        self.decode_response_payload(&payload)
    }
}

fn encode_modbus_ascii(payload: &[u8]) -> Result<Vec<u8>, WireError> {
    let mut bytes = payload.to_vec();
    bytes.push(calc_lrc(&bytes));
    let mut frame = Vec::with_capacity(1 + bytes.len() * 2 + 2);
    frame.push(b':');
    for byte in bytes {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        frame.push(HEX[(byte >> 4) as usize]);
        frame.push(HEX[(byte & 0x0f) as usize]);
    }
    frame.extend_from_slice(b"\r\n");
    Ok(frame)
}
fn encode_modbus_tcp(payload: &[u8], transaction_id: u16) -> Result<Vec<u8>, WireError> {
    let length = u16::try_from(payload.len()).map_err(|_| WireError::FrameTooShort)?;
    let mut frame = Vec::with_capacity(6 + payload.len());
    frame.extend_from_slice(&transaction_id.to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// Parsed successful response PDU. Register and bit payloads retain their
/// wire-order bytes; Station point conversion is a separate typed layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedResponse {
    ReadBits { function_code: u8, data: Vec<u8> },
    ReadRegisters { function_code: u8, data: Vec<u8> },
    WriteEcho { function_code: u8, start_address: u16, value_or_quantity: u16 },
    WriteReadRegisters { data: Vec<u8> },
    FileRecord { function_code: u8, data: Vec<u8> },
    Exception { function_code: u8, exception_code: u8 },
    ExceptionStatus { data: u16, bytes_returned: u8 },
}

/// Decode the unit/function/data payload after transport framing has been
/// removed. The request is supplied to validate request/response pairing.
pub fn decode_response_payload(request: &ReadRequest, payload: &[u8]) -> Result<DecodedResponse, WireError> {
    if payload.len() < 2 { return Err(WireError::FrameTooShort); }
    if payload[0] != request.unit_id {
        return Err(WireError::UnitIdMismatch { expected: request.unit_id, actual: payload[0] });
    }
    let expected = request.function_code;
    let actual = payload[1];
    if actual == (expected | constants::ERROR_FUNCTION) {
        if payload.len() != 3 { return Err(WireError::FrameTooShort); }
        return Ok(DecodedResponse::Exception { function_code: expected, exception_code: payload[2] });
    }
    if actual != expected {
        return Err(WireError::FunctionCodeMismatch { expected, actual });
    }
    match actual {
        constants::READ_COIL_STATUS | constants::READ_INPUT_STATUS
        | constants::READ_HOLDING_REGISTER | constants::READ_INPUT_REGISTER
        | constants::WRITE_READ_REGISTER => {
            if payload.len() < 3 { return Err(WireError::FrameTooShort); }
            let declared = usize::from(payload[2]);
            let data = &payload[3..];
            if declared != data.len() {
                return Err(WireError::InvalidByteCount { declared, actual: data.len() });
            }
            if actual == constants::READ_COIL_STATUS || actual == constants::READ_INPUT_STATUS {
                let max = usize::from(request.quantity).div_ceil(8);
                if declared > max { return Err(WireError::InvalidByteCount { declared, actual: max }); }
                Ok(DecodedResponse::ReadBits { function_code: actual, data: data.to_vec() })
            } else {
                let max = usize::from(request.quantity) * 2;
                if declared > max || declared % 2 != 0 || (actual == constants::WRITE_READ_REGISTER && declared != max) {
                    return Err(WireError::InvalidByteCount { declared, actual: max });
                }
                if actual == constants::WRITE_READ_REGISTER {
                    Ok(DecodedResponse::WriteReadRegisters { data: data.to_vec() })
                } else {
                    Ok(DecodedResponse::ReadRegisters { function_code: actual, data: data.to_vec() })
                }
            }
        }
        constants::FORCE_SINGLE_COIL | constants::PRESET_SINGLE_REGISTER
        | constants::FORCE_MULTIPLE_COILS | constants::PRESET_MULTIPLE_REGISTER => {
            if payload.len() != 6 { return Err(WireError::FrameTooShort); }
            Ok(DecodedResponse::WriteEcho {
                function_code: actual,
                start_address: u16::from_be_bytes([payload[2], payload[3]]),
                value_or_quantity: u16::from_be_bytes([payload[4], payload[5]]),
            })
        }
        constants::READ_FILE_RECORD | constants::WRITE_FILE_RECORD => {
            if payload.len() < 3 { return Err(WireError::FrameTooShort); }
            let declared = usize::from(payload[2]);
            let data = &payload[3..];
            if declared != data.len() {
                return Err(WireError::InvalidByteCount { declared, actual: data.len() });
            }
            Ok(DecodedResponse::FileRecord { function_code: actual, data: data.to_vec() })
        }
        _ => Err(WireError::UnsupportedResponseFunction(actual)),
    }
}

/// Decode a complete RTU response, validating CRC before its PDU.
pub fn decode_rtu_response(request: &ReadRequest, frame: &[u8]) -> Result<DecodedResponse, WireError> {
    if frame.len() < 5 { return Err(WireError::FrameTooShort); }
    if !verify_crc(frame) { return Err(WireError::InvalidCrc); }
    decode_response_payload(request, &frame[..frame.len() - 2])
}

/// Decode a complete ASCII response, validating its envelope and LRC.
pub fn decode_ascii_response(request: &ReadRequest, frame: &[u8]) -> Result<DecodedResponse, WireError> {
    decode_response_payload(request, &decode_ascii_frame(frame)?)
}

/// Decode a complete Modbus TCP response and validate its MBAP header.
pub fn decode_tcp_response(request: &ReadRequest, expected_transaction_id: u16, frame: &[u8]) -> Result<DecodedResponse, WireError> {
    if frame.len() < 9 { return Err(WireError::FrameTooShort); }
    let transaction_id = u16::from_be_bytes([frame[0], frame[1]]);
    if transaction_id != expected_transaction_id {
        return Err(WireError::TransactionIdMismatch { expected: expected_transaction_id, actual: transaction_id });
    }
    let protocol_id = u16::from_be_bytes([frame[2], frame[3]]);
    if protocol_id != 0 { return Err(WireError::InvalidMbapProtocolId(protocol_id)); }
    let declared = usize::from(u16::from_be_bytes([frame[4], frame[5]]));
    let actual = frame.len() - 6;
    if declared != actual { return Err(WireError::InvalidMbapLength { declared, actual }); }
    decode_response_payload(request, &frame[6..])
}

/// Decode a complete TCP write acknowledgement, validating MBAP and the
/// echoed address/value-or-quantity against the original Niagara write request.
pub fn decode_write_response_payload(
    request: &WriteRequest, payload: &[u8],
) -> Result<DecodedResponse, WireError> {
    if payload.len() < 2 { return Err(WireError::FrameTooShort); }
    if payload[0] != request.unit_id {
        return Err(WireError::UnitIdMismatch { expected: request.unit_id, actual: payload[0] });
    }
    if payload[1] == (request.function_code | constants::ERROR_FUNCTION) {
        if payload.len() != 3 { return Err(WireError::FrameTooShort); }
        return Ok(DecodedResponse::Exception { function_code: request.function_code, exception_code: payload[2] });
    }
    if payload[1] != request.function_code {
        return Err(WireError::FunctionCodeMismatch { expected: request.function_code, actual: payload[1] });
    }
    if payload.len() != 6 { return Err(WireError::FrameTooShort); }
    let address = u16::from_be_bytes([payload[2], payload[3]]);
    if address != request.start_address {
        return Err(WireError::WriteEchoMismatch { field: "address".to_owned(), expected: request.start_address, actual: address });
    }
    let echoed = u16::from_be_bytes([payload[4], payload[5]]);
    let expected = match request.function_code {
        constants::FORCE_SINGLE_COIL | constants::PRESET_SINGLE_REGISTER => {
            if request.data.len() < 2 { return Err(WireError::WriteDataTooShort { function_code: request.function_code, required: 2, actual: request.data.len() }); }
            u16::from_be_bytes([request.data[0], request.data[1]])
        }
        constants::FORCE_MULTIPLE_COILS | constants::PRESET_MULTIPLE_REGISTER => request.quantity,
        other => return Err(WireError::UnsupportedResponseFunction(other)),
    };
    if echoed != expected {
        return Err(WireError::WriteEchoMismatch { field: "value/quantity".to_owned(), expected, actual: echoed });
    }
    Ok(DecodedResponse::WriteEcho { function_code: request.function_code, start_address: address, value_or_quantity: echoed })
}

pub fn decode_rtu_write_response(request: &WriteRequest, frame: &[u8]) -> Result<DecodedResponse, WireError> {
    if frame.len() < 5 { return Err(WireError::FrameTooShort); }
    if !verify_crc(frame) { return Err(WireError::InvalidCrc); }
    decode_write_response_payload(request, &frame[..frame.len()-2])
}

pub fn decode_ascii_write_response(request: &WriteRequest, frame: &[u8]) -> Result<DecodedResponse, WireError> {
    let payload = decode_ascii_frame(frame)?;
    decode_write_response_payload(request, &payload)
}

pub fn decode_tcp_write_response(
    request: &WriteRequest, expected_transaction_id: u16, frame: &[u8],
) -> Result<DecodedResponse, WireError> {
    if frame.len() < 9 { return Err(WireError::FrameTooShort); }
    let transaction_id = u16::from_be_bytes([frame[0], frame[1]]);
    if transaction_id != expected_transaction_id {
        return Err(WireError::TransactionIdMismatch { expected: expected_transaction_id, actual: transaction_id });
    }
    let protocol_id = u16::from_be_bytes([frame[2], frame[3]]);
    if protocol_id != 0 { return Err(WireError::InvalidMbapProtocolId(protocol_id)); }
    let declared = usize::from(u16::from_be_bytes([frame[4], frame[5]]));
    if declared != frame.len() - 6 { return Err(WireError::InvalidMbapLength { declared, actual: frame.len() - 6 }); }
    decode_write_response_payload(request, &frame[6..])
}

/// Niagara ModbusOutputStream.writeInt(): least-significant byte first.
pub fn write_int_le(value: u16) -> [u8; 2] {
    value.to_le_bytes()
}

/// Niagara ModbusOutputStream.writeWord(): most-significant byte first.
pub fn write_word_be(value: u16) -> [u8; 2] {
    value.to_be_bytes()
}

/// Niagara ModbusMessage.calcLRC().
pub fn calc_lrc(bytes: &[u8]) -> u8 {
    let sum = bytes.iter().fold(0u8, |acc, byte| acc.wrapping_add(*byte));
    (!sum).wrapping_add(1)
}

/// Verifies an LRC appended to the payload.
pub fn verify_lrc(frame: &[u8]) -> bool {
    frame.len() >= 2 && calc_lrc(&frame[..frame.len() - 1]) == frame[frame.len() - 1]
}

/// Returns the integer representation used by Niagara calcCRC(): the standard
/// Modbus CRC16 bytes are swapped in the integer so writeCRC() emits wire order.
pub fn niagara_crc_value(bytes: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for byte in bytes {
        crc ^= u16::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    crc.swap_bytes()
}

/// Verifies the two trailing RTU CRC bytes in wire order.
pub fn verify_crc(frame: &[u8]) -> bool {
    if frame.len() < 3 {
        return false;
    }
    let crc = niagara_crc_value(&frame[..frame.len() - 2]);
    frame[frame.len() - 2] == (crc >> 8) as u8 && frame[frame.len() - 1] == crc as u8
}

/// Mirrors ModbusInputStream.convertAscii2Rtu() byte-for-byte: discard the
/// first input byte, then decode pairs as hex nibbles. Niagara's Character.digit
/// result is masked with 0x0f, so an invalid digit becomes nibble 0x0f. This low-level
/// compatibility function does not validate LRC or strip CRLF.
pub fn convert_ascii_to_rtu_niagara(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len() / 2);
    let mut index = if input.is_empty() { 0 } else { 1 };
    while index < input.len() {
        let high = niagara_hex_digit(input[index]);
        let low = niagara_hex_digit(input.get(index + 1).copied().unwrap_or(0xff));
        output.push((high << 4) | low);
        index += 2;
    }
    output
}

/// Mirrors ModbusInputStream.readHexWord().
pub fn read_hex_word_niagara(input: &[u8]) -> u16 {
    let mut value = 0u16;
    for index in 0..4 {
        let byte = input.get(index).copied().unwrap_or(0xff);
        value = (value << 4) | u16::from(niagara_hex_digit(byte));
    }
    value
}

/// Mirrors ModbusInputStream.readHexByte().
pub fn read_hex_byte_niagara(input: &[u8]) -> u8 {
    let high = input
        .first()
        .copied()
        .map(niagara_hex_digit)
        .unwrap_or(0x0f);
    let low = input.get(1).copied().map(niagara_hex_digit).unwrap_or(0x0f);
    (high << 4) | low
}

fn niagara_hex_digit(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0x0f,
    }
}

/// Converts a complete Modbus ASCII frame to its binary payload, checking LRC.
/// The returned bytes exclude the leading colon, LRC, and CRLF.
pub fn decode_ascii_frame(frame: &[u8]) -> Result<Vec<u8>, WireError> {
    if frame.len() < 7 || frame[0] != b':' || !frame.ends_with(b"\r\n") {
        return Err(WireError::InvalidAsciiFrame);
    }
    let encoded = &frame[1..frame.len() - 2];
    if encoded.is_empty() || encoded.len() % 2 != 0 {
        return Err(WireError::InvalidAsciiFrame);
    }
    let mut decoded = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_chunks::<2>().0 {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        decoded.push((high << 4) | low);
    }
    if !verify_lrc(&decoded) {
        return Err(WireError::InvalidLrc);
    }
    decoded.pop();
    Ok(decoded)
}

fn hex_digit(byte: u8) -> Result<u8, WireError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(WireError::InvalidHexDigit(byte)),
    }
}

/// Mirrors ModbusMessage.getResponseMsgSize().
pub fn response_message_size(function_code: u8, quantity: u16) -> usize {
    use constants::*;
    match function_code {
        READ_COIL_STATUS | READ_INPUT_STATUS => 5 + usize::from(quantity).div_ceil(8),
        READ_HOLDING_REGISTER | READ_INPUT_REGISTER | WRITE_READ_REGISTER => 5 + usize::from(quantity) * 2,
        FORCE_SINGLE_COIL
        | PRESET_SINGLE_REGISTER
        | FORCE_MULTIPLE_COILS
        | PRESET_MULTIPLE_REGISTER => 8,
        READ_EXCEPTION_STATUS => 4 + usize::from(quantity),
        8..=14 => 5,
        _ => 5,
    }
}

/// Niagara's bounded transaction ID sequence: starts at 1 and wraps after max.
#[derive(Debug, Default)]
pub struct TransactionIdSequence {
    next: std::sync::atomic::AtomicU32,
}

impl TransactionIdSequence {
    pub fn next(&self, max_transaction_id: u16) -> u16 {
        use std::sync::atomic::Ordering;
        let max = u32::from(max_transaction_id);
        loop {
            let current = self.next.load(Ordering::Relaxed);
            let base = if current >= max { 0 } else { current };
            let next = base + 1;
            if self
                .next
                .compare_exchange(current, next, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
            {
                return next as u16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ReadRequest {
        ReadRequest::new(1, constants::READ_HOLDING_REGISTER, 0, 10)
    }

    #[test]
    fn niagara_fc20_file_read_matches_reference_subrequest_layout() {
        let request = FileRecordReadRequest {
            unit_id: 1, file_number: 2, start_record: 10, record_length: 2,
        };
        let payload = request.encode_payload().unwrap();
        assert_eq!(payload, [1, 20, 7, 6, 0, 2, 0, 10, 0, 2]);
        let rtu = request.encode_rtu().unwrap();
        assert_eq!(&rtu[..10], payload.as_slice());
        assert!(verify_crc(&rtu));
        let tcp = request.encode_tcp(0x1234).unwrap();
        assert_eq!(&tcp[..8], &[0x12, 0x34, 0, 0, 0, 10, 1, 20]);
        assert_eq!(request.rtu_response_size().unwrap(), 11);
    }

    #[test]
    fn niagara_fc20_response_checks_reference_and_record_byte_counts() {
        let request = FileRecordReadRequest {
            unit_id: 1, file_number: 2, start_record: 10, record_length: 2,
        };
        assert_eq!(request.decode_response_payload(&[1, 20, 6, 6, 4, 0x12, 0x34, 0x56, 0x78]).unwrap(),
            DecodedResponse::FileRecord { function_code: 20, data: vec![0x12, 0x34, 0x56, 0x78] });
        assert_eq!(request.decode_response_payload(&[1, 20, 6, 5, 4, 0x12, 0x34, 0x56, 0x78]),
            Err(WireError::FileRecordResponseMismatch));
        assert_eq!(request.decode_response_payload(&[1, 20, 5, 6, 3, 0x12, 0x34, 0x56, 0x78]),
            Err(WireError::FileRecordResponseMismatch));
    }

    #[test]
    fn niagara_fc21_file_write_matches_reference_echo_layout() {
        let request = FileRecordWriteRequest {
            unit_id: 1, file_number: 2, start_record: 10,
            record_length: 2, data: vec![0x11, 0x22, 0x33, 0x44],
        };
        let payload = request.encode_payload().unwrap();
        assert_eq!(payload, [1, 21, 11, 6, 0, 2, 0, 10, 0, 2, 0x11, 0x22, 0x33, 0x44]);
        assert_eq!(request.decode_response_payload(&payload).unwrap(),
            DecodedResponse::FileRecord { function_code: 21, data: payload[3..].to_vec() });
        let mut bad_echo = payload.clone();
        *bad_echo.last_mut().unwrap() ^= 1;
        assert_eq!(request.decode_response_payload(&bad_echo), Err(WireError::FileRecordResponseMismatch));
        assert_eq!(request.rtu_response_size().unwrap(), 16);
        assert!(verify_crc(&request.encode_rtu().unwrap()));
    }

    #[test]
    fn file_record_ascii_frames_keep_niagara_crlf_and_lrc_envelope() {
        let read = FileRecordReadRequest {
            unit_id: 7, file_number: 0x1234, start_record: 0x0102, record_length: 1,
        };
        let frame = read.encode_ascii().unwrap();
        assert_eq!(&frame[..1], b":");
        assert_eq!(&frame[frame.len() - 2..], b"\r\n");
        assert_eq!(decode_ascii_frame(&frame).unwrap(), read.encode_payload().unwrap());

        let write = FileRecordWriteRequest {
            unit_id: 7, file_number: 0x1234, start_record: 0x0102,
            record_length: 1, data: vec![0xaa, 0x55],
        };
        let frame = write.encode_ascii().unwrap();
        assert_eq!(decode_ascii_frame(&frame).unwrap(), write.encode_payload().unwrap());
    }

    #[test]
    fn file_record_requests_reject_invalid_lengths_and_write_payload_sizes() {
        let read = FileRecordReadRequest { unit_id: 1, file_number: 1, start_record: 0, record_length: 0 };
        assert!(matches!(read.encode_payload(), Err(WireError::InvalidFileRecordLength { .. })));
        let write = FileRecordWriteRequest {
            unit_id: 1, file_number: 1, start_record: 0, record_length: 2, data: vec![1, 2],
        };
        assert_eq!(write.validate(), Err(WireError::FileRecordDataLengthMismatch { expected: 4, actual: 2 }));
    }

    #[test]
    fn rtu_frame_matches_niagara_crc_byte_order() {
        assert_eq!(
            request().encode_rtu(),
            [0x01, 0x03, 0x00, 0x00, 0x00, 0x0a, 0xc5, 0xcd]
        );
        assert!(verify_crc(&request().encode_rtu()));
    }

    #[test]
    fn ascii_frame_matches_niagara_hex_envelope_and_lrc() {
        let frame = request().encode_ascii();
        assert_eq!(frame, b":01030000000AF2\r\n");
        assert_eq!(decode_ascii_frame(&frame).unwrap(), [1, 3, 0, 0, 0, 10]);
    }

    #[test]
    fn tcp_frame_matches_niagara_mbap_layout() {
        assert_eq!(
            request().encode_tcp(0x1234),
            [0x12, 0x34, 0, 0, 0, 6, 1, 3, 0, 0, 0, 10]
        );
    }


    #[test]
    fn fc23_request_matches_niagara_layout_for_all_transports() {
        let request = WriteReadRequest::new(1, 0x10, 2, 0x20, 2, [0x12, 0x34, 0xab, 0xcd]);
        assert_eq!(request.encode_payload().unwrap(),
            [1, 23, 0, 0x10, 0, 2, 0, 0x20, 0, 2, 4, 0x12, 0x34, 0xab, 0xcd]);
        let rtu = request.encode_rtu().unwrap();
        assert_eq!(&rtu[..15], &[1, 23, 0, 0x10, 0, 2, 0, 0x20, 0, 2, 4, 0x12, 0x34, 0xab, 0xcd]);
        assert!(verify_crc(&rtu));
        assert_eq!(request.encode_tcp(0x1234).unwrap(),
            [0x12, 0x34, 0, 0, 0, 15, 1, 23, 0, 0x10, 0, 2, 0, 0x20, 0, 2, 4, 0x12, 0x34, 0xab, 0xcd]);
        assert_eq!(decode_ascii_frame(&request.encode_ascii().unwrap()).unwrap(), request.encode_payload().unwrap());
        assert_eq!(request.response_request(), ReadRequest::new(1, 23, 0x10, 2));
        assert_eq!(request.rtu_response_size(), 9);
    }

    #[test]
    fn fc23_rejects_invalid_quantities_and_write_data_length() {
        assert_eq!(WriteReadRequest::new(1, 0, 126, 0, 1, [0, 1]).encode_payload(),
            Err(WireError::InvalidFunctionQuantity { function_code: 23, quantity: 126, maximum: 125 }));
        assert_eq!(WriteReadRequest::new(1, 0, 1, 0, 122, vec![0; 244]).encode_payload(),
            Err(WireError::InvalidFunctionQuantity { function_code: 23, quantity: 122, maximum: 121 }));
        assert_eq!(WriteReadRequest::new(1, 0, 1, 0, 2, [0, 1]).encode_payload(),
            Err(WireError::WriteDataLengthMismatch { expected: 4, actual: 2 }));
    }

    #[test]
    fn fc23_response_requires_exact_read_quantity() {
        let request = ReadRequest::new(1, constants::WRITE_READ_REGISTER, 0x10, 2);
        assert_eq!(decode_response_payload(&request, &[1, 23, 2, 0xaa, 0xbb]),
            Err(WireError::InvalidByteCount { declared: 2, actual: 4 }));
        assert_eq!(decode_response_payload(&request, &[1, 23, 4, 0xaa, 0xbb, 0xcc, 0xdd]),
            Ok(DecodedResponse::WriteReadRegisters { data: vec![0xaa, 0xbb, 0xcc, 0xdd] }));
    }

    #[test]
    fn single_register_write_matches_niagara_fc06_payload() {
        let request = WriteRequest::new(1, constants::PRESET_SINGLE_REGISTER, 0, 1, [0x12, 0x34]);
        let frame = request.encode_rtu().unwrap();
        assert_eq!(&frame[..6], &[1, 6, 0, 0, 0x12, 0x34]);
        assert!(verify_crc(&frame));
        assert_eq!(
            request.encode_tcp(0x1234).unwrap(),
            [0x12, 0x34, 0, 0, 0, 6, 1, 6, 0, 0, 0x12, 0x34]
        );
    }

    #[test]
    fn multiple_register_write_matches_niagara_fc16_payload() {
        let request = WriteRequest::new(
            1,
            constants::PRESET_MULTIPLE_REGISTER,
            0,
            2,
            [0, 10, 0, 11],
        );
        assert_eq!(
            request.encode_payload().unwrap(),
            [1, 16, 0, 0, 0, 2, 4, 0, 10, 0, 11]
        );
        let tcp = request.encode_tcp(0x1234).unwrap();
        assert_eq!(&tcp[..7], &[0x12, 0x34, 0, 0, 0, 11, 1]);
    }

    #[test]
    fn single_write_requires_two_data_bytes() {
        let request = WriteRequest::new(1, constants::PRESET_SINGLE_REGISTER, 0, 1, [0x12]);
        assert_eq!(
            request.encode_payload(),
            Err(WireError::WriteDataTooShort {
                function_code: constants::PRESET_SINGLE_REGISTER,
                required: 2,
                actual: 1,
            })
        );
    }

    #[test]
    fn response_size_matches_niagara_switch() {
        assert_eq!(response_message_size(1, 8), 6);
        assert_eq!(response_message_size(1, 9), 7);
        assert_eq!(response_message_size(3, 10), 25);
        assert_eq!(response_message_size(6, 1), 8);
    }

    #[test]
    fn decodes_rtu_read_register_response() {
        let request = ReadRequest::new(1, constants::READ_HOLDING_REGISTER, 0x10, 2);
        let mut frame = vec![1, 3, 4, 0x12, 0x34, 0xab, 0xcd];
        let crc = niagara_crc_value(&frame);
        frame.extend_from_slice(&[(crc >> 8) as u8, crc as u8]);
        assert_eq!(decode_rtu_response(&request, &frame).unwrap(),
            DecodedResponse::ReadRegisters { function_code: 3, data: vec![0x12,0x34,0xab,0xcd] });
    }

    #[test]
    fn decodes_tcp_response_and_validates_transaction_id() {
        let request = ReadRequest::new(7, constants::READ_INPUT_REGISTER, 0, 1);
        let frame = [0x12,0x34,0,0,0,5,7,4,2,0xbe,0xef];
        assert_eq!(decode_tcp_response(&request, 0x1234, &frame).unwrap(),
            DecodedResponse::ReadRegisters { function_code: 4, data: vec![0xbe,0xef] });
        assert_eq!(decode_tcp_response(&request, 0x1235, &frame),
            Err(WireError::TransactionIdMismatch { expected: 0x1235, actual: 0x1234 }));
    }

    #[test]
    fn decodes_ascii_bit_response() {
        let request = ReadRequest::new(1, constants::READ_COIL_STATUS, 0, 8);
        let mut payload = vec![1, 1, 1, 0x5a];
        payload.push(calc_lrc(&payload));
        let mut frame = vec![b':'];
        for byte in payload { frame.extend_from_slice(format!("{byte:02X}").as_bytes()); }
        frame.extend_from_slice(b"\r\n");
        assert_eq!(decode_ascii_response(&request, &frame).unwrap(),
            DecodedResponse::ReadBits { function_code: 1, data: vec![0x5a] });
    }

    #[test]
    fn decodes_modbus_exception_without_losing_original_function() {
        let request = ReadRequest::new(1, constants::READ_HOLDING_REGISTER, 0, 1);
        assert_eq!(decode_response_payload(&request, &[1, 0x83, 2]),
            Ok(DecodedResponse::Exception { function_code: 3, exception_code: 2 }));
    }

    #[test]
    fn rejects_mismatched_response_byte_count() {
        let request = ReadRequest::new(1, constants::READ_HOLDING_REGISTER, 0, 2);
        assert_eq!(decode_response_payload(&request, &[1, 3, 4, 0, 1]),
            Err(WireError::InvalidByteCount { declared: 4, actual: 2 }));
    }

    #[test]
    fn transaction_ids_start_at_one_and_wrap() {
        let ids = TransactionIdSequence::default();
        assert_eq!(ids.next(2), 1);
        assert_eq!(ids.next(2), 2);
        assert_eq!(ids.next(2), 1);
    }

    #[test]
    fn niagara_ascii_stream_conversion_preserves_its_invalid_digit_quirk() {
        assert_eq!(
            convert_ascii_to_rtu_niagara(b":01030000000AF2"),
            [1, 3, 0, 0, 0, 10, 0xf2]
        );
        assert_eq!(
            convert_ascii_to_rtu_niagara(b":01030000000AF2\r\n"),
            [1, 3, 0, 0, 0, 10, 0xf2, 0xff]
        );
        assert_eq!(read_hex_word_niagara(b"ABCD"), 0xabcd);
        assert_eq!(read_hex_byte_niagara(b"Z?"), 0xff);
    }

    #[test]
    fn niagara_transport_mode_ordinals_are_stable() {
        assert_eq!(TransportMode::Ascii.niagara_com_type(), 0);
        assert_eq!(TransportMode::Rtu.niagara_com_type(), 1);
        assert_eq!(TransportMode::Tcp.niagara_com_type(), 2);
        assert_eq!(
            TransportMode::from_niagara_com_type(2),
            Some(TransportMode::Tcp)
        );
        assert_eq!(TransportMode::from_niagara_com_type(3), None);
    }

    #[test]
    fn lrc_and_crc_reject_corrupted_frames() {
        let mut ascii = request().encode_ascii();
        let lrc_index = ascii.len() - 4;
        ascii[lrc_index] ^= 1;
        assert!(decode_ascii_frame(&ascii).is_err());

        let mut rtu = request().encode_rtu();
        rtu[2] ^= 1;
        assert!(!verify_crc(&rtu));
    }
}
