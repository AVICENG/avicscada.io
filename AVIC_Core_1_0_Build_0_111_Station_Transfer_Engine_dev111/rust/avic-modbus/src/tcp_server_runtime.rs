//! Incremental Modbus TCP server framing recovered from Niagara's MBAP
//! message path. A decoder is owned per accepted socket; it preserves partial
//! headers/bodies and emits every complete ADU without assuming read boundaries.
use crate::server_dispatch::ServerDispatchResult;

pub const MBAP_HEADER_BYTES: usize = 7;
pub const MIN_MBAP_LENGTH: usize = 2; // unit id + function
pub const MAX_MBAP_LENGTH: usize = 254; // unit id + maximum 253-byte PDU

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpServerFrameError {
    InvalidProtocolId(u16),
    InvalidLength(usize),
    BufferLimit { attempted: usize, maximum: usize },
    InvalidResponseLength(usize),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpServerRequest {
    pub transaction_id: u16,
    pub unit_id: u8,
    /// Function code and function-specific data; transport header is removed.
    pub pdu: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpServerFrameDecoder {
    buffer: Vec<u8>,
    maximum_buffer: usize,
}
impl Default for TcpServerFrameDecoder {
    fn default() -> Self { Self::new(64 * 1024) }
}
impl TcpServerFrameDecoder {
    pub fn new(maximum_buffer: usize) -> Self {
        Self { buffer: Vec::new(), maximum_buffer: maximum_buffer.max(MBAP_HEADER_BYTES + MIN_MBAP_LENGTH) }
    }
    pub fn buffered_len(&self) -> usize { self.buffer.len() }
    pub fn reset(&mut self) { self.buffer.clear(); }

    /// Feed arbitrary TCP chunks. Incomplete ADUs remain buffered; coalesced
    /// ADUs are all returned in wire order.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<TcpServerRequest>, TcpServerFrameError> {
        let attempted = self.buffer.len().saturating_add(bytes.len());
        if attempted > self.maximum_buffer {
            self.buffer.clear();
            return Err(TcpServerFrameError::BufferLimit { attempted, maximum: self.maximum_buffer });
        }
        self.buffer.extend_from_slice(bytes);
        let mut requests = Vec::new();
        loop {
            if self.buffer.len() < MBAP_HEADER_BYTES { break; }
            let protocol = u16::from_be_bytes([self.buffer[2], self.buffer[3]]);
            if protocol != 0 { self.buffer.clear(); return Err(TcpServerFrameError::InvalidProtocolId(protocol)); }
            let length = usize::from(u16::from_be_bytes([self.buffer[4], self.buffer[5]]));
            if !(MIN_MBAP_LENGTH..=MAX_MBAP_LENGTH).contains(&length) {
                self.buffer.clear();
                return Err(TcpServerFrameError::InvalidLength(length));
            }
            let frame_length = 6usize + length;
            if self.buffer.len() < frame_length { break; }
            let transaction_id = u16::from_be_bytes([self.buffer[0], self.buffer[1]]);
            let unit_id = self.buffer[6];
            let pdu = self.buffer[7..frame_length].to_vec();
            if pdu.is_empty() {
                self.buffer.drain(..frame_length);
                return Err(TcpServerFrameError::InvalidLength(length));
            }
            requests.push(TcpServerRequest { transaction_id, unit_id, pdu });
            self.buffer.drain(..frame_length);
        }
        Ok(requests)
    }
}

/// Rebuild a TCP ADU with the request transaction ID and unit ID. Response
/// dispatch remains shared with RTU/ASCII and is not duplicated here.
pub fn encode_tcp_server_response(transaction_id: u16, unit_id: u8, result: &ServerDispatchResult) -> Result<Vec<u8>, TcpServerFrameError> {
    let payload = result.encode_payload(unit_id);
    let length = payload.len();
    if !(MIN_MBAP_LENGTH..=MAX_MBAP_LENGTH).contains(&length) {
        return Err(TcpServerFrameError::InvalidResponseLength(length));
    }
    let mut frame = Vec::with_capacity(6 + length);
    frame.extend_from_slice(&transaction_id.to_be_bytes());
    frame.extend_from_slice(&0u16.to_be_bytes());
    frame.extend_from_slice(&(length as u16).to_be_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

/// Multi-device server path: resolve each MBAP Unit ID to its own Niagara
/// slave device and its own register/point image. Unknown or disabled units
/// are ignored and receive no response, as in Niagara's unsolicited receiver.
pub fn dispatch_tcp_server_chunk_for_units(
    decoder: &mut TcpServerFrameDecoder,
    incoming: &[u8],
    registry: &mut crate::server_units::ServerUnitRegistry,
    admission: &mut impl crate::station_bridge::StationCommandAdmission,
) -> Result<Vec<Vec<u8>>, TcpServerFrameError> {
    let requests = decoder.feed(incoming)?;
    let mut responses = Vec::with_capacity(requests.len());
    for request in requests {
        let Some(device) = registry.get_mut(request.unit_id) else { continue };
        let mut dispatch_pdu = Vec::with_capacity(request.pdu.len() + 1);
        dispatch_pdu.push(request.unit_id);
        dispatch_pdu.extend_from_slice(&request.pdu);
        let Some(result) = crate::server_dispatch::dispatch_server_request_for_unit(
            &dispatch_pdu, device, admission,
        ) else { continue };
        responses.push(encode_tcp_server_response(request.transaction_id, request.unit_id, &result)?);
    }
    Ok(responses)
}

/// End-to-end TCP session step: decode all complete requests in this socket
/// chunk, pass each PDU through the shared Station-gated server dispatcher,
/// and encode one response ADU per request in arrival order.
pub fn dispatch_tcp_server_chunk(
    decoder: &mut TcpServerFrameDecoder,
    incoming: &[u8],
    memory: &mut crate::server::ServerDeviceMemory,
    bridge: &crate::station_bridge::StationModbusBridge,
    admission: &mut impl crate::station_bridge::StationCommandAdmission,
) -> Result<Vec<Vec<u8>>, TcpServerFrameError> {
    let requests = decoder.feed(incoming)?;
    let mut responses = Vec::with_capacity(requests.len());
    for request in requests {
        let mut dispatch_pdu = Vec::with_capacity(request.pdu.len() + 1);
        dispatch_pdu.push(request.unit_id);
        dispatch_pdu.extend_from_slice(&request.pdu);
        let result = crate::server_dispatch::dispatch_server_request(
            &dispatch_pdu, memory, bridge, admission,
        );
        responses.push(encode_tcp_server_response(
            request.transaction_id, request.unit_id, &result,
        )?);
    }
    Ok(responses)
}
