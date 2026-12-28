//! Niagara Modbus client runtime semantics recovered from the client JAR bytecode.
//! This is the Rust-owned model for proxy subscription, poll-group selection,
//! device communication health, writable-address uniqueness and poll dispatch.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PollRegisterKind { HoldingRegister, InputRegister, DiscreteCoil, DiscreteInput }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyDataSource { DevicePoll, PointPoll }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyRunState { Stopped, Running }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientProxyConfig {
    pub point_id: String,
    pub register_kind: PollRegisterKind,
    pub absolute_address: u32,
    pub register_count: u16,
    pub writable: bool,
    pub valid_address: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollSpan {
    pub register_kind: PollRegisterKind,
    pub start_address: u32,
    pub consecutive_points: u16,
    pub read_group_size: u16,
    pub active: bool,
    pub response_bytes: Vec<u8>,
    pub last_error: Option<String>,
}

impl PollSpan {
    pub fn covers(&self, address: u32, count: u16) -> bool {
        self.active && count > 0 && address >= self.start_address
            && address.saturating_add(u32::from(count)) <= self.start_address.saturating_add(u32::from(self.consecutive_points))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyRuntime {
    pub config: ClientProxyConfig,
    pub state: ProxyRunState,
    pub subscribed: bool,
    pub config_fault: bool,
    pub stale: bool,
    pub data_source: ProxyDataSource,
    pub last_poll_span: Option<usize>,
    pub last_value: Option<Vec<u8>>,
    pub read_error: Option<String>,
    pub writable_collision: bool,
}

impl ProxyRuntime {
    pub fn new(config: ClientProxyConfig) -> Self {
        Self { config, state: ProxyRunState::Stopped, subscribed: false, config_fault: false,
            stale: true, data_source: ProxyDataSource::PointPoll, last_poll_span: None,
            last_value: None, read_error: None, writable_collision: false }
    }

    /// Niagara started(): address is resolved before subscription; duplicate
    /// writable address faults the later point and makes its address invalid.
    pub fn start(&mut self, writable_addresses: &mut BTreeMap<(PollRegisterKind, u32), String>) {
        self.state = ProxyRunState::Running;
        self.stale = true;
        self.config_fault = !self.config.valid_address;
        self.writable_collision = false;
        if self.config.writable && self.config.valid_address {
            let key = (self.config.register_kind, self.config.absolute_address);
            match writable_addresses.entry(key) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(self.config.point_id.clone());
                }
                std::collections::btree_map::Entry::Occupied(_) => {
                    self.writable_collision = true;
                    self.config_fault = true;
                    self.config.valid_address = false;
                }
            }
        }
    }

    pub fn stop(&mut self, writable_addresses: &mut BTreeMap<(PollRegisterKind, u32), String>) {
        if self.config.writable {
            let key = (self.config.register_kind, self.config.absolute_address);
            if writable_addresses.get(&key).is_some_and(|id| id == &self.config.point_id) {
                writable_addresses.remove(&key);
            }
        }
        self.subscribed = false;
        self.last_poll_span = None;
        self.state = ProxyRunState::Stopped;
    }

    pub fn subscribe(&mut self, spans: &[PollSpan]) {
        if self.state != ProxyRunState::Running { return; }
        self.subscribed = true;
        self.stale = true;
        self.assign_poll_group(spans);
    }

    pub fn unsubscribe(&mut self) {
        self.subscribed = false;
        self.last_poll_span = None;
    }

    /// Niagara getPollGroupCode(): find the active poll entry covering this
    /// point's absolute address and register width. Otherwise poll individually.
    pub fn assign_poll_group(&mut self, spans: &[PollSpan]) {
        let found = spans.iter().position(|span| span.register_kind == self.config.register_kind
            && span.covers(self.config.absolute_address, self.config.register_count));
        self.last_poll_span = found;
        self.data_source = if found.is_some() { ProxyDataSource::DevicePoll } else { ProxyDataSource::PointPoll };
    }

    /// Called only after a successful device poll has filled its poll-entry
    /// response buffer. Every subscribed proxy sharing the entry is dispatched.
    pub fn accept_device_poll(&mut self, span_index: usize, spans: &[PollSpan]) -> bool {
        if !self.subscribed || self.config_fault || self.last_poll_span != Some(span_index) { return false; }
        let Some(span) = spans.get(span_index) else { return false };
        let offset = self.config.absolute_address.saturating_sub(span.start_address) as usize;
        let (byte_offset, byte_count) = match self.config.register_kind {
            PollRegisterKind::HoldingRegister | PollRegisterKind::InputRegister => (offset.saturating_mul(2), usize::from(self.config.register_count).saturating_mul(2)),
            PollRegisterKind::DiscreteCoil | PollRegisterKind::DiscreteInput => (offset / 8, (usize::from(self.config.register_count).saturating_add(7)) / 8),
        };
        let Some(end) = byte_offset.checked_add(byte_count) else { return false };
        if end > span.response_bytes.len() {
            self.read_error = Some(format!("poll response too short: need {end} bytes, got {}", span.response_bytes.len()));
            self.stale = true;
            return false;
        }
        self.last_value = Some(span.response_bytes[byte_offset..end].to_vec());
        self.read_error = None;
        self.stale = false;
        true
    }

    pub fn accept_point_poll(&mut self, response: Result<Vec<u8>, String>) {
        if self.config_fault { return; }
        match response {
            Ok(bytes) => { self.last_value = Some(bytes); self.read_error = None; self.stale = false; }
            Err(error) => { self.read_error = Some(error); self.stale = true; }
        }
    }

    pub fn writable_command_allowed(&self) -> bool {
        self.state == ProxyRunState::Running && self.config.writable && self.config.valid_address
            && !self.config_fault && !self.writable_collision
    }
}

/// Niagara BModbusClientDevice.doPing() reachability state.
/// Unlike the ordinary poll failure threshold, Niagara marks a device down
/// only when pingsFailed is strictly greater than maxFailsUntilDeviceDown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PingHealth {
    pub consecutive_failures: u32,
    pub down: bool,
}

impl PingHealth {
    /// A valid response (including Modbus exceptions other than gateway
    /// path/target failures 10 and 11) proves that the device is reachable.
    /// A timeout/no response or exception 10/11 increments the ping streak.
    pub fn record_response(
        &mut self,
        response: Option<&crate::protocol::DecodedResponse>,
        max_fails_until_device_down: u32,
    ) -> bool {
        let reachable = match response {
            Some(crate::protocol::DecodedResponse::Exception { exception_code, .. }) =>
                !matches!(*exception_code, 10 | 11),
            Some(_) => true,
            None => false,
        };
        if reachable {
            self.consecutive_failures = 0;
            self.down = false;
        } else {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            self.down = self.consecutive_failures > max_fails_until_device_down;
        }
        self.down
    }

    pub fn reset(&mut self) {
        self.consecutive_failures = 0;
        self.down = false;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientDeviceRuntime {
    pub max_fails_until_down: u32,
    pub consecutive_failures: u32,
    pub ping_failures: u32,
    pub ping_health: PingHealth,
    pub online: bool,
    pub read_communication_error: bool,
    pub poll_registered: bool,
    pub writable_addresses: BTreeMap<(PollRegisterKind, u32), String>,
    pub poll_spans: Vec<PollSpan>,
    pub communication_counters: crate::diagnostics::DeviceCommunicationCounters,
}

impl ClientDeviceRuntime {
    pub fn new(max_fails_until_down: u32) -> Self {
        Self { max_fails_until_down: max_fails_until_down.max(1), consecutive_failures: 0,
            ping_failures: 0, ping_health: PingHealth::default(), online: false, read_communication_error: false,
            poll_registered: false, writable_addresses: BTreeMap::new(), poll_spans: Vec::new(),
            communication_counters: crate::diagnostics::DeviceCommunicationCounters::default() }
    }

    pub fn set_poll_spans(&mut self, spans: Vec<PollSpan>) { self.poll_spans = spans; }

    pub fn diagnostics(&self) -> crate::diagnostics::DeviceCommunicationCounters {
        self.communication_counters
    }

    pub fn spy_snapshot(&self) -> crate::diagnostics::DeviceSpySnapshot {
        self.communication_counters.spy_snapshot()
    }

    pub fn record_crc_error(&mut self) { self.communication_counters.record_crc_error(); }
    pub fn record_lrc_error(&mut self) { self.communication_counters.record_lrc_error(); }
    pub fn record_transaction_id_error(&mut self) { self.communication_counters.record_transaction_id_error(); }

    pub fn record_request_count(&mut self, count: usize) {
        self.communication_counters.record_requests(u64::try_from(count).unwrap_or(u64::MAX));
    }

    pub fn record_timeout(&mut self) {
        self.communication_counters.record_timeout();
    }

    /// Niagara marks the device down only after the configured consecutive
    /// failure threshold; a successful transaction resets the streak.
    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.read_communication_error = false;
        self.online = true;
    }

    pub fn record_failure(&mut self) -> bool {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.read_communication_error = true;
        if self.consecutive_failures >= self.max_fails_until_down { self.online = false; }
        !self.online
    }

    pub fn record_ping_failure(&mut self) -> bool {
        self.record_ping_response(None)
    }

    /// Apply the dedicated Niagara status-monitor result to this device.
    /// A failed ping below the strict threshold does not mark the device down;
    /// a reachable response clears both ping and ordinary read-failure state.
    pub fn record_ping_response(
        &mut self,
        response: Option<&crate::protocol::DecodedResponse>,
    ) -> bool {
        let reachable = match response {
            Some(crate::protocol::DecodedResponse::Exception { exception_code, .. }) =>
                !matches!(*exception_code, 10 | 11),
            Some(_) => true,
            None => false,
        };
        let down = self.ping_health.record_response(response, self.max_fails_until_down);
        self.ping_failures = self.ping_health.consecutive_failures;
        if reachable {
            self.online = true;
            self.read_communication_error = false;
            self.consecutive_failures = 0;
        } else if down {
            self.online = false;
            self.read_communication_error = true;
        }
        down
    }

    pub fn reset_ping_failures(&mut self) { self.ping_failures = 0; self.ping_health.reset(); }

    pub fn start_polling(&mut self) { self.poll_registered = true; }
    pub fn stop_polling(&mut self) { self.poll_registered = false; }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollDispatch {
    pub span_index: usize,
    pub function_code: u8,
    pub start_address: u32,
    pub quantity: u16,
}

/// Niagara PollGroup dispatch uses FC04/03 for input/holding registers and
/// FC02/01 for discrete inputs/coils respectively.
pub fn poll_dispatch(span_index: usize, span: &PollSpan) -> Option<PollDispatch> {
    if !span.active || span.consecutive_points == 0 || span.read_group_size == 0 { return None; }
    let function_code = match span.register_kind {
        PollRegisterKind::HoldingRegister => 3,
        PollRegisterKind::InputRegister => 4,
        PollRegisterKind::DiscreteCoil => 1,
        PollRegisterKind::DiscreteInput => 2,
    };
    Some(PollDispatch { span_index, function_code, start_address: span.start_address,
        quantity: span.consecutive_points.min(span.read_group_size) })
}

/// Rebuild subscriptions after address/type/range edits. Niagara first
/// unsubscribes, clears the cached group key, resolves the address, then
/// subscribes again; this helper makes that transition explicit.
pub fn rebuild_proxy_subscription(proxy: &mut ProxyRuntime, spans: &[PollSpan]) {
    if proxy.subscribed {
        proxy.unsubscribe();
        proxy.assign_poll_group(spans);
        proxy.subscribed = true;
    } else {
        proxy.last_poll_span = None;
    }
}

/// Ensure one writable point owns a physical register address. Register kind
/// participates in identity: holding register 1 and coil 1 are distinct.
pub fn writable_address_collisions(proxies: &[ClientProxyConfig]) -> BTreeSet<String> {
    let mut owners = BTreeMap::<(PollRegisterKind, u32), &str>::new();
    let mut collisions = BTreeSet::new();
    for proxy in proxies.iter().filter(|p| p.writable && p.valid_address) {
        let key = (proxy.register_kind, proxy.absolute_address);
        if let Some(owner) = owners.get(&key) {
            collisions.insert((*owner).to_string());
            collisions.insert(proxy.point_id.clone());
        } else {
            owners.insert(key, &proxy.point_id);
        }
    }
    collisions
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientWireMode { TcpOrRtu, Ascii }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadChunk {
    pub function_code: u8,
    pub start_address: u32,
    pub quantity: u16,
    pub destination_byte_offset: usize,
    pub expected_data_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientReadError {
    UnsupportedFunction(u8),
    EmptyRange,
    InvalidGroupSize,
    AddressOverflow,
    InvalidPollEntry,
    MissingPollBuffer,
    PollBufferTooShort { required: usize, actual: usize },
    ResponseCountMismatch { requests: usize, responses: usize },
    UnexpectedReadResponse { expected_function: u8 },
    ReadResponseLengthMismatch { expected: usize, actual: usize },
}

impl core::fmt::Display for ClientReadError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnsupportedFunction(fc) => write!(f, "unsupported Modbus read function {fc}"),
            Self::EmptyRange => write!(f, "Modbus read range is empty"),
            Self::InvalidGroupSize => write!(f, "Modbus poll group size must be nonzero"),
            Self::AddressOverflow => write!(f, "Modbus address range overflows"),
            Self::InvalidPollEntry => write!(f, "requested range is outside Niagara poll entry"),
            Self::MissingPollBuffer => write!(f, "Niagara poll entry has no response buffer"),
            Self::PollBufferTooShort { required, actual } => write!(f, "poll buffer needs {required} bytes, got {actual}"),
            Self::ResponseCountMismatch { requests, responses } => write!(f, "poll batch has {requests} requests but {responses} responses"),
            Self::UnexpectedReadResponse { expected_function } => write!(f, "unexpected response type for Modbus function {expected_function}"),
            Self::ReadResponseLengthMismatch { expected, actual } => write!(f, "poll response needs {expected} data bytes, got {actual}"),
        }
    }
}
impl std::error::Error for ClientReadError {}

/// Niagara BModbusClientDevice.readRegisters(): the result buffer is
/// allocated as (quantity / group + 1) * group registers. Requests are capped
/// at 125 - (125 % group), halved for ASCII. The final request deliberately
/// rounds a non-aligned remainder up to the next group boundary; any spare
/// buffer bytes in an exactly aligned range remain zero-filled.
pub fn register_read_buffer_bytes(
    quantity: u16, read_group_size: u16,
) -> Result<usize, ClientReadError> {
    if quantity == 0 { return Err(ClientReadError::EmptyRange); }
    if read_group_size == 0 { return Err(ClientReadError::InvalidGroupSize); }
    let groups = usize::from(quantity / read_group_size).checked_add(1)
        .ok_or(ClientReadError::AddressOverflow)?;
    groups.checked_mul(usize::from(read_group_size))
        .and_then(|registers| registers.checked_mul(2))
        .ok_or(ClientReadError::AddressOverflow)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterReadPlan {
    pub chunks: Vec<ReadChunk>,
    /// Exact Niagara poll byte-array capacity, including the spare group
    /// allocated when quantity is an exact multiple of read_group_size.
    pub response_buffer_bytes: usize,
}

pub fn build_register_read_plan_with_buffer(
    function_code: u8,
    start_address: u32,
    quantity: u16,
    read_group_size: u16,
    mode: ClientWireMode,
) -> Result<RegisterReadPlan, ClientReadError> {
    if function_code != 3 && function_code != 4 { return Err(ClientReadError::UnsupportedFunction(function_code)); }
    if quantity == 0 { return Err(ClientReadError::EmptyRange); }
    if read_group_size == 0 { return Err(ClientReadError::InvalidGroupSize); }
    let end = start_address.checked_add(u32::from(quantity)).ok_or(ClientReadError::AddressOverflow)?;
    if end > 65_536 { return Err(ClientReadError::AddressOverflow); }
    let response_buffer_bytes = register_read_buffer_bytes(quantity, read_group_size)?;
    let mut cap = 125u16.saturating_sub(125 % read_group_size);
    if mode == ClientWireMode::Ascii { cap /= 2; }
    if cap == 0 { return Err(ClientReadError::InvalidGroupSize); }
    let mut remaining = quantity;
    let mut address = start_address;
    let mut byte_offset = 0usize;
    let mut chunks = Vec::new();
    while remaining > 0 {
        let take = if remaining > cap {
            cap
        } else {
            remaining.checked_add(remaining % read_group_size)
                .ok_or(ClientReadError::AddressOverflow)?
        };
        let request_end = address.checked_add(u32::from(take))
            .ok_or(ClientReadError::AddressOverflow)?;
        if request_end > 65_536 { return Err(ClientReadError::AddressOverflow); }
        let bytes = usize::from(take).checked_mul(2)
            .ok_or(ClientReadError::AddressOverflow)?;
        chunks.push(ReadChunk {
            function_code, start_address: address, quantity: take,
            destination_byte_offset: byte_offset, expected_data_bytes: bytes,
        });
        remaining = remaining.saturating_sub(take);
        address = request_end;
        byte_offset = byte_offset.checked_add(bytes)
            .ok_or(ClientReadError::AddressOverflow)?;
    }
    Ok(RegisterReadPlan { chunks, response_buffer_bytes })
}

/// Compatibility projection for callers that only need the wire requests.
pub fn build_register_read_plan(
    function_code: u8,
    start_address: u32,
    quantity: u16,
    read_group_size: u16,
    mode: ClientWireMode,
) -> Result<Vec<ReadChunk>, ClientReadError> {
    Ok(build_register_read_plan_with_buffer(
        function_code, start_address, quantity, read_group_size, mode,
    )?.chunks)
}

/// Niagara readStatusRegisters(): discrete reads use a 2000-bit cap, halved
/// for ASCII, and return packed bytes. Unlike register reads, no group-size
/// alignment is applied.
pub fn build_status_read_plan(
    function_code: u8,
    start_address: u32,
    quantity: u16,
    mode: ClientWireMode,
) -> Result<Vec<ReadChunk>, ClientReadError> {
    if function_code != 1 && function_code != 2 { return Err(ClientReadError::UnsupportedFunction(function_code)); }
    if quantity == 0 { return Err(ClientReadError::EmptyRange); }
    let end = start_address.checked_add(u32::from(quantity)).ok_or(ClientReadError::AddressOverflow)?;
    if end > 65_536 { return Err(ClientReadError::AddressOverflow); }
    let cap = if mode == ClientWireMode::Ascii { 1000u16 } else { 2000u16 };
    let mut remaining = quantity;
    let mut address = start_address;
    let mut bit_offset = 0usize;
    let mut chunks = Vec::new();
    while remaining > 0 {
        let take = remaining.min(cap);
        let bytes = usize::from(take).div_ceil(8);
        chunks.push(ReadChunk { function_code, start_address: address, quantity: take,
            destination_byte_offset: bit_offset / 8, expected_data_bytes: bytes });
        remaining -= take;
        address += u32::from(take);
        bit_offset += usize::from(take);
    }
    Ok(chunks)
}

/// Reassemble a completed Niagara device poll into its original byte buffer.
/// The returned buffer uses the Java allocation size (which may exceed the
/// wire payload because readRegisters allocates one spare group). Each response
/// is copied at the exact offset associated with its corresponding request.
pub fn assemble_poll_read_responses(
    chunks: &[ReadChunk],
    responses: &[crate::protocol::DecodedResponse],
    response_buffer_bytes: usize,
) -> Result<Vec<u8>, ClientReadError> {
    if chunks.len() != responses.len() {
        return Err(ClientReadError::ResponseCountMismatch {
            requests: chunks.len(), responses: responses.len(),
        });
    }
    let mut buffer = vec![0u8; response_buffer_bytes];
    for (chunk, response) in chunks.iter().zip(responses) {
        let data = match (chunk.function_code, response) {
            (1 | 2, crate::protocol::DecodedResponse::ReadBits { function_code, data })
                if *function_code == chunk.function_code => data,
            (3 | 4, crate::protocol::DecodedResponse::ReadRegisters { function_code, data })
                if *function_code == chunk.function_code => data,
            _ => return Err(ClientReadError::UnexpectedReadResponse {
                expected_function: chunk.function_code,
            }),
        };
        if data.len() != chunk.expected_data_bytes {
            return Err(ClientReadError::ReadResponseLengthMismatch {
                expected: chunk.expected_data_bytes, actual: data.len(),
            });
        }
        let end = chunk.destination_byte_offset.checked_add(data.len())
            .ok_or(ClientReadError::AddressOverflow)?;
        if end > buffer.len() {
            return Err(ClientReadError::PollBufferTooShort { required: end, actual: buffer.len() });
        }
        buffer[chunk.destination_byte_offset..end].copy_from_slice(data);
    }
    Ok(buffer)
}

/// Port of getHoldingRegisterValues/getInputRegisterValues: validate the
/// absolute address against the poll entry and slice exactly 2*count bytes.
pub fn slice_poll_register_values(span: &PollSpan, address: u32, count: u16) -> Result<Vec<u8>, ClientReadError> {
    if !matches!(span.register_kind, PollRegisterKind::HoldingRegister | PollRegisterKind::InputRegister)
        || !span.covers(address, count) { return Err(ClientReadError::InvalidPollEntry); }
    if span.response_bytes.is_empty() { return Err(ClientReadError::MissingPollBuffer); }
    let offset = (address - span.start_address) as usize * 2;
    let len = usize::from(count) * 2;
    let end = offset.checked_add(len).ok_or(ClientReadError::AddressOverflow)?;
    if end > span.response_bytes.len() {
        return Err(ClientReadError::PollBufferTooShort { required: end, actual: span.response_bytes.len() });
    }
    Ok(span.response_bytes[offset..end].to_vec())
}

/// Port of getCoilStatusValues/getInputStatusValues: select packed status
/// bytes by bit-address offset, preserving the first and last partial byte.
pub fn slice_poll_status_values(span: &PollSpan, address: u32, count: u16) -> Result<Vec<u8>, ClientReadError> {
    if !matches!(span.register_kind, PollRegisterKind::DiscreteCoil | PollRegisterKind::DiscreteInput)
        || !span.covers(address, count) { return Err(ClientReadError::InvalidPollEntry); }
    if span.response_bytes.is_empty() { return Err(ClientReadError::MissingPollBuffer); }
    let bit_offset = (address - span.start_address) as usize;
    let first_byte = bit_offset / 8;
    let bit_shift = bit_offset % 8;
    let output_len = (bit_shift + usize::from(count)).div_ceil(8);
    let end = first_byte.checked_add(output_len).ok_or(ClientReadError::AddressOverflow)?;
    if end > span.response_bytes.len() {
        return Err(ClientReadError::PollBufferTooShort { required: end, actual: span.response_bytes.len() });
    }
    let mut output = vec![0u8; output_len];
    for bit in 0..usize::from(count) {
        let source_bit = bit_offset + bit;
        if span.response_bytes[source_bit / 8] & (1 << (source_bit % 8)) != 0 {
            let target_bit = bit_shift + bit;
            output[target_bit / 8] |= 1 << (target_bit % 8);
        }
    }
    Ok(output)
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteOperation {
    pub function_code: u8,
    pub address: u32,
    pub quantity: u16,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteCompletion { Accepted, Failed(u8) }

/// Niagara accepts Modbus exception 5 (Acknowledge/Pending) as an accepted
/// asynchronous write; every other exception is a write failure.
pub const fn classify_write_response(exception_code: Option<u8>) -> WriteCompletion {
    match exception_code {
        None | Some(0) | Some(5) => WriteCompletion::Accepted,
        Some(code) => WriteCompletion::Failed(code),
    }
}

/// Build the exact numeric output transaction sequence used by
/// BModbusClientNumericProxyExt.updateOutput(). FC06 is default, FC16 is
/// selected by the device preset-multiple flag. The legacy FC06 32-bit path
/// issues a second single-register write at address+1 using the second word.
pub fn numeric_write_operations(
    address: u32,
    data: &[u8],
    preset_multiple: bool,
) -> Result<Vec<WriteOperation>, ClientReadError> {
    if data.len() != 2 && data.len() != 4 { return Err(ClientReadError::InvalidPollEntry); }
    let function_code = if preset_multiple { 16 } else { 6 };
    if data.len() == 4 && function_code == 6 {
        let next_address = address.checked_add(1).ok_or(ClientReadError::AddressOverflow)?;
        Ok(vec![
            WriteOperation { function_code: 6, address, quantity: 2, data: data.to_vec() },
            WriteOperation { function_code: 6, address: next_address, quantity: 1, data: data[2..4].to_vec() },
        ])
    } else {
        Ok(vec![WriteOperation { function_code, address, quantity: (data.len() / 2) as u16, data: data.to_vec() }])
    }
}

/// Boolean proxy writes are single-coil FC05 by default and FC15 when the
/// network force-multiple-coil option is enabled. Input status is read-only.
pub fn boolean_write_operation(address: u32, value: bool, force_multiple: bool) -> WriteOperation {
    WriteOperation { function_code: if force_multiple { 15 } else { 5 }, address,
        quantity: 1, data: vec![if value { 0xff } else { 0x00 }, 0x00] }
}

/// A writable proxy is read/write only for holding registers or coils.
/// Input registers and discrete inputs are read-only, matching Niagara's
/// point extension mode decisions.
pub const fn proxy_is_writable(register_kind: PollRegisterKind) -> bool {
    matches!(register_kind, PollRegisterKind::HoldingRegister | PollRegisterKind::DiscreteCoil)
}

/// FC06's legacy multi-register behavior requires a second write after the
/// first successful/accepted response. A first response failure stops sequence.
pub fn next_numeric_write_operation(
    operations: &[WriteOperation],
    completed_index: usize,
    exception_code: Option<u8>,
) -> Result<Option<WriteOperation>, u8> {
    match classify_write_response(exception_code) {
        WriteCompletion::Failed(code) => Err(code),
        WriteCompletion::Accepted => Ok(operations.get(completed_index + 1).cloned()),
    }
}


#[cfg(test)]
mod ping_health_tests {
    use super::*;
    use crate::protocol::DecodedResponse;

    #[test]
    fn ping_health_uses_niagara_strict_greater_than_failure_threshold() {
        let mut health = PingHealth::default();
        for _ in 0..3 { assert!(!health.record_response(None, 3)); }
        assert_eq!(health.consecutive_failures, 3);
        assert!(!health.down);
        assert!(health.record_response(None, 3));
        assert_eq!(health.consecutive_failures, 4);
        assert!(health.down);
    }

    #[test]
    fn ordinary_modbus_exception_proves_reachability_but_gateway_exceptions_do_not() {
        let mut health = PingHealth::default();
        assert!(!health.record_response(Some(&DecodedResponse::Exception { function_code: 3, exception_code: 2 }), 2));
        assert_eq!(health.consecutive_failures, 0);
        assert!(!health.record_response(Some(&DecodedResponse::Exception { function_code: 3, exception_code: 10 }), 2));
        assert_eq!(health.consecutive_failures, 1);
        assert!(!health.record_response(Some(&DecodedResponse::ReadRegisters { function_code: 3, data: vec![0, 1] }), 2));
        assert_eq!(health.consecutive_failures, 0);
    }
}


#[cfg(test)]
mod client_device_ping_integration_tests {
    use super::*;
    use crate::protocol::DecodedResponse;

    #[test]
    fn ping_state_changes_online_only_after_niagara_threshold_and_recovers_on_response() {
        let mut device = ClientDeviceRuntime::new(2);
        device.online = true;
        assert!(!device.record_ping_response(None));
        assert!(device.online);
        assert!(!device.record_ping_response(None));
        assert!(device.online);
        assert!(device.record_ping_response(None));
        assert!(!device.online);
        assert!(device.read_communication_error);
        assert!(!device.record_ping_response(Some(&DecodedResponse::ReadRegisters { function_code: 3, data: vec![0, 7] })));
        assert!(device.online);
        assert!(!device.read_communication_error);
        assert_eq!(device.ping_failures, 0);
    }

    #[test]
    fn client_device_spy_counters_track_requests_and_timeouts_separately() {
        let mut device = ClientDeviceRuntime::new(2);
        device.record_request_count(3);
        device.record_timeout();
        assert_eq!(
            device.diagnostics(),
            crate::diagnostics::DeviceCommunicationCounters { requests: 3, timeouts: 1, ..Default::default() }
        );
        device.record_request_count(usize::MAX);
        assert_eq!(device.diagnostics().requests, u64::MAX);
    }
}
