//! Stateful AVAQ request/response channel above an authenticated OS transport.
//!
//! This module owns one in-flight acquisition request and independent
//! per-direction frame sequencing. It does not open sockets/pipes, authenticate
//! OS peers, schedule polls, own Worker processes, or publish Point values.
//! The transport adapter must authenticate the OS peer and create the
//! AuthenticatedAcquisitionBinding before constructing this channel.

use crate::acquisition_binding::{
    AcquisitionBindingError, AuthenticatedAcquisitionBinding,
};
use crate::acquisition_contract::{
    AcquisitionDispatchNack, AcquisitionDispatchReceipt, AcquisitionProtocolResponse,
    AcquisitionReadRequest, AcquisitionReadResult,
};
use crate::acquisition_frame::{
    decode_dispatch_nack_frame, decode_dispatch_receipt_frame,
    decode_protocol_response_frame, decode_read_result_frame,
    encode_read_request_frame, validate_acquisition_frame,
    AcquisitionFrameError, AcquisitionFrameKind, AcquisitionFrameSequenceError,
    AcquisitionFrameSequenceGuard, ACQUISITION_FRAME_HEADER_SIZE,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionChannelError {
    RequestAlreadyInFlight,
    NoRequestInFlight,
    Binding(AcquisitionBindingError),
    Frame(AcquisitionFrameError),
    Sequence(AcquisitionFrameSequenceError),
    UnexpectedFrameKind(AcquisitionFrameKind),
    FrameSequenceExhausted,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AcquisitionChannelEvent {
    DispatchAccepted(AcquisitionDispatchReceipt),
    ProtocolResponse(AcquisitionProtocolResponse),
    ReadResult(AcquisitionReadResult),
    DispatchRejected(AcquisitionDispatchNack),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquisitionFrameDisposition {
    Accepted,
    ExactDuplicateIgnored,
}

#[derive(Clone, Debug)]
pub struct AcquisitionChannelSession {
    binding: AuthenticatedAcquisitionBinding,
    next_outbound_frame_sequence: u64,
    inbound_sequence: AcquisitionFrameSequenceGuard,
    in_flight: Option<AcquisitionReadRequest>,
}

impl AcquisitionChannelSession {
    pub fn new(binding: AuthenticatedAcquisitionBinding) -> Self {
        Self {
            binding,
            next_outbound_frame_sequence: 1,
            inbound_sequence: AcquisitionFrameSequenceGuard::default(),
            in_flight: None,
        }
    }

    /// Encode and retain exactly one request until its result or dispatch NACK.
    /// Frame sequence is independent from the semantic dispatch_sequence.
    pub fn begin_request(
        &mut self,
        request: AcquisitionReadRequest,
    ) -> Result<Vec<u8>, AcquisitionChannelError> {
        if self.in_flight.is_some() {
            return Err(AcquisitionChannelError::RequestAlreadyInFlight);
        }
        self.binding
            .validate_request(&request)
            .map_err(AcquisitionChannelError::Binding)?;
        let frame_sequence = self.next_outbound_frame_sequence;
        let next_sequence = frame_sequence
            .checked_add(1)
            .ok_or(AcquisitionChannelError::FrameSequenceExhausted)?;
        let frame = encode_read_request_frame(&request, frame_sequence)
            .map_err(AcquisitionChannelError::Frame)?;
        self.next_outbound_frame_sequence = next_sequence;
        self.in_flight = Some(request);
        Ok(frame)
    }

    /// Admit one Worker frame. Sequence state commits only after typed payload
    /// and request/session fences pass, so malformed frames cannot consume a
    /// sequence number or complete an in-flight operation.
    pub fn accept_worker_frame(
        &mut self,
        frame: &[u8],
    ) -> Result<(AcquisitionFrameDisposition, Option<AcquisitionChannelEvent>), AcquisitionChannelError> {
        let header = validate_acquisition_frame(frame)
            .map_err(AcquisitionChannelError::Frame)?;
        let payload = &frame[ACQUISITION_FRAME_HEADER_SIZE..];
        let sequence_token = self
            .inbound_sequence
            .preview(&header, payload)
            .map_err(AcquisitionChannelError::Sequence)?;
        if sequence_token.acceptance().duplicate {
            return Ok((AcquisitionFrameDisposition::ExactDuplicateIgnored, None));
        }

        let request = self
            .in_flight
            .as_ref()
            .ok_or(AcquisitionChannelError::NoRequestInFlight)?;

        let event = match header.kind {
            AcquisitionFrameKind::DispatchAccepted => {
                AcquisitionChannelEvent::DispatchAccepted(
                    decode_dispatch_receipt_frame(frame, request)
                        .map_err(AcquisitionChannelError::Frame)?,
                )
            }
            AcquisitionFrameKind::ProtocolResponse => {
                AcquisitionChannelEvent::ProtocolResponse(
                    decode_protocol_response_frame(frame, request)
                        .map_err(AcquisitionChannelError::Frame)?,
                )
            }
            AcquisitionFrameKind::ReadResult => {
                let result = decode_read_result_frame(frame, request)
                    .map_err(AcquisitionChannelError::Frame)?;
                self.binding
                    .validate_result(request, &result)
                    .map_err(AcquisitionChannelError::Binding)?;
                AcquisitionChannelEvent::ReadResult(result)
            }
            AcquisitionFrameKind::Nack => {
                AcquisitionChannelEvent::DispatchRejected(
                    decode_dispatch_nack_frame(frame, request)
                        .map_err(AcquisitionChannelError::Frame)?,
                )
            }
            other => return Err(AcquisitionChannelError::UnexpectedFrameKind(other)),
        };

        self.inbound_sequence
            .commit(sequence_token)
            .map_err(AcquisitionChannelError::Sequence)?;

        if matches!(
            event,
            AcquisitionChannelEvent::ReadResult(_)
                | AcquisitionChannelEvent::DispatchRejected(_)
        ) {
            self.in_flight = None;
        }
        Ok((AcquisitionFrameDisposition::Accepted, Some(event)))
    }

    pub fn in_flight_request(&self) -> Option<&AcquisitionReadRequest> {
        self.in_flight.as_ref()
    }

    pub fn next_outbound_frame_sequence(&self) -> u64 {
        self.next_outbound_frame_sequence
    }

    pub fn last_inbound_frame_sequence(&self) -> u64 {
        self.inbound_sequence.last_sequence()
    }

    pub fn binding(&self) -> &AuthenticatedAcquisitionBinding {
        &self.binding
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acquisition_contract::tests::{
        dispatch_nack, dispatch_receipt, protocol_response, request, success_result,
    };
    use crate::acquisition_frame::{
        encode_dispatch_nack_frame, encode_dispatch_receipt_frame,
        encode_protocol_response_frame, encode_read_result_frame,
        decode_read_request_frame,
    };

    fn session() -> AcquisitionChannelSession {
        let request = request();
        let binding = AuthenticatedAcquisitionBinding::after_peer_authentication(
            crate::acquisition_binding::AcquisitionSessionIdentity {
                station_id: request.station_id,
                artifact_id: request.artifact_id,
                generation: request.generation,
                worker_id: request.worker_id,
                driver_instance_id: request.driver_instance_id,
                worker_epoch: request.worker_epoch,
                worker_session_id: request.worker_session_id,
            },
        )
        .unwrap();
        AcquisitionChannelSession::new(binding)
    }

    #[test]
    fn request_uses_transport_sequence_independent_of_dispatch_sequence() {
        let mut channel = session();
        let request = request();
        let frame = channel.begin_request(request.clone()).unwrap();
        let decoded = decode_read_request_frame(&frame).unwrap();
        assert_eq!(decoded, request);
        assert_eq!(channel.next_outbound_frame_sequence(), 2);
        assert_eq!(channel.in_flight_request(), Some(&request));
        assert_eq!(
            channel.begin_request(request),
            Err(AcquisitionChannelError::RequestAlreadyInFlight)
        );
    }

    #[test]
    fn receipt_and_protocol_response_do_not_complete_request() {
        let mut channel = session();
        let request = request();
        channel.begin_request(request.clone()).unwrap();

        let receipt = dispatch_receipt(&request);
        let frame = encode_dispatch_receipt_frame(&receipt, &request, 1).unwrap();
        let (_, event) = channel.accept_worker_frame(&frame).unwrap();
        assert_eq!(event, Some(AcquisitionChannelEvent::DispatchAccepted(receipt)));
        assert!(channel.in_flight_request().is_some());

        let protocol = protocol_response(&request);
        let frame = encode_protocol_response_frame(&protocol, &request, 2).unwrap();
        let (_, event) = channel.accept_worker_frame(&frame).unwrap();
        assert_eq!(event, Some(AcquisitionChannelEvent::ProtocolResponse(protocol)));
        assert!(channel.in_flight_request().is_some());
    }

    #[test]
    fn read_result_completes_only_matching_in_flight_request() {
        let mut channel = session();
        let request = request();
        channel.begin_request(request.clone()).unwrap();
        let result = success_result(&request);
        let frame = encode_read_result_frame(&result, &request, 1).unwrap();

        let (_, event) = channel.accept_worker_frame(&frame).unwrap();
        assert_eq!(event, Some(AcquisitionChannelEvent::ReadResult(result)));
        assert!(channel.in_flight_request().is_none());
        assert_eq!(channel.last_inbound_frame_sequence(), 1);
    }

    #[test]
    fn nack_completes_dispatch_and_uses_independent_frame_sequence() {
        let mut channel = session();
        let request = request();
        channel.begin_request(request.clone()).unwrap();
        let nack = dispatch_nack(&request);
        // Deliberately different from request.dispatch_sequence (9).
        let frame = encode_dispatch_nack_frame(&nack, &request, 1).unwrap();

        let (_, event) = channel.accept_worker_frame(&frame).unwrap();
        assert_eq!(event, Some(AcquisitionChannelEvent::DispatchRejected(nack)));
        assert!(channel.in_flight_request().is_none());
    }

    #[test]
    fn exact_duplicate_worker_frame_is_ignored_without_reapplying_event() {
        let mut channel = session();
        let request = request();
        channel.begin_request(request.clone()).unwrap();
        let receipt = dispatch_receipt(&request);
        let frame = encode_dispatch_receipt_frame(&receipt, &request, 1).unwrap();

        assert_eq!(
            channel.accept_worker_frame(&frame).unwrap().0,
            AcquisitionFrameDisposition::Accepted
        );
        assert_eq!(
            channel.accept_worker_frame(&frame).unwrap(),
            (AcquisitionFrameDisposition::ExactDuplicateIgnored, None)
        );
        assert!(channel.in_flight_request().is_some());
    }

    #[test]
    fn stale_generation_result_does_not_consume_frame_sequence_or_complete_request() {
        let mut channel = session();
        let request = request();
        channel.begin_request(request.clone()).unwrap();
        let mut stale = success_result(&request);
        stale.generation += 1;
        let frame = encode_read_result_frame(&stale, &request, 1).unwrap();

        assert!(channel.accept_worker_frame(&frame).is_err());
        assert_eq!(channel.last_inbound_frame_sequence(), 0);
        assert!(channel.in_flight_request().is_some());
    }

    #[test]
    fn nack_decoder_accepts_transport_sequence_distinct_from_dispatch_sequence() {
        let request = request();
        let nack = dispatch_nack(&request);
        let frame = encode_dispatch_nack_frame(&nack, &request, 4).unwrap();
        assert_eq!(decode_dispatch_nack_frame(&frame, &request).unwrap(), nack);
    }
}
