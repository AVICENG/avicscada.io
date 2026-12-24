#![allow(clippy::type_complexity)]

//! Windows per-Worker Named Pipe telemetry transport.
//!
//! The pipe DACL limits access to the configured Worker SID. Every accepted
//! connection is additionally bound to the Supervisor-pinned PID and the
//! impersonated client TokenUser SID. This endpoint carries telemetry only.

#![cfg(windows)]

use crate::driver_admission::DriverAdmissionApproval;
use crate::host_control::{DataPlaneEndpointLease, DataPlaneEndpointManager};
#[cfg(test)]
use crate::lifecycle::WorkerLifecycleState;
use crate::station_control_service::StationRuntimeControlClient;
use crate::station_runtime::StationRuntime;
use crate::worker_contract::{
    validate_worker_frame, WorkerFrameHeader, WorkerFrameKind, WORKER_FRAME_MAGIC,
    WORKER_HEADER_SIZE, WORKER_MAX_PAYLOAD_BYTES, WORKER_PROTOCOL_MAJOR, WORKER_PROTOCOL_MINOR,
};
use crate::worker_ingress::{
    EndpointArmState, EndpointBindingIdentity, TrustedWorkerIngressBinding, WorkerIngressError,
    WorkerIngressHub, WorkerPoint,
};
use crate::worker_payload::decode_telemetry_batch;
use crate::worker_registry::PreparedWorkerInstance;
use crate::worker_session::{SequenceAcceptance, WorkerSequenceDiagnostics, WorkerSessionGuard};
#[cfg(test)]
use crate::WorkerRuntimeBinding;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
    ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, RevertToSelf, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    ImpersonateNamedPipeClient, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken, SetEvent,
    WaitForSingleObject,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const SDDL_REVISION_1: u32 = 1;
const PIPE_BUFFER_BYTES: u32 = (WORKER_HEADER_SIZE as u32) + 64 * 1024;

#[derive(Clone, Debug)]
pub struct WorkerNamedPipeConfig {
    /// Local path: \\.\pipe\avic-worker-{worker-id}
    pub pipe_name: String,
    /// SID of the Runtime Host service account.
    pub host_sid: String,
    /// SID of the dedicated Worker service account.
    pub worker_sid: String,
    /// Exact process ID carried by the authenticated Station Runtime binding.
    pub worker_pid: u32,
    pub worker_id: String,
    /// Host-bound source identity; never accepted from the frame payload.
    pub source_id: String,
    pub station_generation: u64,
    pub io_timeout: Duration,
}

pub struct WorkerNamedPipeEndpoint {
    pipe: OwnedHandle,
    config: WorkerNamedPipeConfig,
    session_guard: Mutex<WorkerSessionGuard>,
    /// Exact BACnet RPC responses are replayed for duplicate sequence/correlation IDs.
    app_response_cache: Mutex<BTreeMap<u64, (u64, WorkerFrameKind, Vec<u8>)>>,
    receive_lock: Mutex<()>,
}

fn build_cached_app_response(
    header: &WorkerFrameHeader,
    kind: WorkerFrameKind,
    payload: &[u8],
) -> io::Result<Vec<u8>> {
    if !matches!(
        kind,
        WorkerFrameKind::AppResponse1 | WorkerFrameKind::AppResponse2
    ) || payload.len() > WORKER_MAX_PAYLOAD_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid cached BACnet RPC response",
        ));
    }
    let mut reply = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
    reply[0..4].copy_from_slice(&WORKER_FRAME_MAGIC.to_be_bytes());
    reply[4..6].copy_from_slice(&WORKER_PROTOCOL_MAJOR.to_be_bytes());
    reply[6..8].copy_from_slice(&WORKER_PROTOCOL_MINOR.to_be_bytes());
    reply[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
    reply[10..12].copy_from_slice(&(kind as u16).to_be_bytes());
    reply[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    reply[20..20 + header.worker_id.len()].copy_from_slice(header.worker_id.as_bytes());
    reply[84..92].copy_from_slice(&header.station_generation.to_be_bytes());
    reply[92..100].copy_from_slice(&header.sequence.to_be_bytes());
    reply[100..108].copy_from_slice(&header.correlation_id.to_be_bytes());
    reply[WORKER_HEADER_SIZE..].copy_from_slice(payload);
    validate_worker_frame(&reply)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    Ok(reply)
}

fn write_cached_app_response<W: std::io::Write>(
    cache: &BTreeMap<u64, (u64, WorkerFrameKind, Vec<u8>)>,
    header: &WorkerFrameHeader,
    response_kind: WorkerFrameKind,
    output: &mut W,
) -> io::Result<bool> {
    let Some(payload) = cache
        .get(&header.sequence)
        .filter(|(correlation, kind, _)| {
            *correlation == header.correlation_id && *kind == response_kind
        })
        .map(|(_, _, payload)| payload.as_slice())
    else {
        return Ok(false);
    };
    let frame = build_cached_app_response(header, response_kind, payload)?;
    output.write_all(&frame)?;
    Ok(true)
}

impl WorkerNamedPipeEndpoint {
    pub fn bind(config: WorkerNamedPipeConfig) -> io::Result<Self> {
        validate_config(&config)?;
        let host_sid = current_process_sid()?;
        if !host_sid.eq_ignore_ascii_case(&config.host_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "configured Host SID does not match Runtime Host process token",
            ));
        }
        let pipe = create_pipe(&config)?;
        let session_guard =
            WorkerSessionGuard::new(config.worker_id.clone(), config.station_generation).map_err(
                |error| io::Error::new(io::ErrorKind::InvalidInput, format!("{error:?}")),
            )?;
        Ok(Self {
            pipe,
            config,
            session_guard: Mutex::new(session_guard),
            app_response_cache: Mutex::new(BTreeMap::new()),
            receive_lock: Mutex::new(()),
        })
    }

    /// Production receive path. A Station-issued binding is checked against
    /// the current Runtime registry before duplicate ACK or bounded enqueue.
    pub fn receive_and_enqueue_trusted(
        &self,
        hub: &mut WorkerIngressHub,
        runtime: &mut StationRuntime,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
    ) -> io::Result<(u32, WorkerFrameHeader, SequenceAcceptance, usize)> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| io::Error::other("Worker Named Pipe receive lock poisoned"))?;
        let result = self.receive_inner(
            hub,
            receive_timestamp_ns,
            server_timestamp_ns,
            Some((runtime, binding, now_monotonic_ms)),
        );
        unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle() as HANDLE) };
        result
    }

    /// Production owner-forwarding path. The endpoint authenticates the Named Pipe
    /// peer, then submits decoded telemetry to the single Station Runtime owner.
    /// ACK is emitted only after the owner has accepted the bounded batch.
    pub fn receive_and_forward(
        &self,
        client: &StationRuntimeControlClient,
        expected_identity: &EndpointBindingIdentity,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
        owner_timeout: Duration,
    ) -> io::Result<(u32, WorkerFrameHeader, SequenceAcceptance, usize)> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| io::Error::other("Worker Named Pipe receive lock poisoned"))?;
        let pipe = self.pipe.as_raw_handle() as HANDLE;
        let deadline = Instant::now() + self.config.io_timeout;
        let result = (|| {
            connect_pipe(pipe, deadline)?;
            let mut io = PipeDeadlineIo { pipe, deadline };
            let mut header_bytes = [0u8; WORKER_HEADER_SIZE];
            io.read_exact(&mut header_bytes)?;
            let payload_length =
                u32::from_be_bytes(header_bytes[16..20].try_into().expect("fixed header")) as usize;
            if payload_length > WORKER_MAX_PAYLOAD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Worker Data Plane payload exceeds the protocol maximum",
                ));
            }
            let mut frame = Vec::with_capacity(WORKER_HEADER_SIZE + payload_length);
            frame.extend_from_slice(&header_bytes);
            frame.resize(WORKER_HEADER_SIZE + payload_length, 0);
            io.read_exact(&mut frame[WORKER_HEADER_SIZE..])?;

            let mut actual_pid = 0u32;
            if unsafe { GetNamedPipeClientProcessId(pipe, &mut actual_pid) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if actual_pid != self.config.worker_pid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Named Pipe client PID does not match Supervisor binding",
                ));
            }
            let actual_sid = impersonated_client_sid(pipe)?;
            if !actual_sid.eq_ignore_ascii_case(&self.config.worker_sid) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Named Pipe client SID is not the registered Worker identity",
                ));
            }

            let parsed = validate_worker_frame(&frame).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            if parsed.worker_id != self.config.worker_id
                || parsed.kind != WorkerFrameKind::TelemetryBatch
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 2, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "frame is not a telemetry batch for this Worker endpoint",
                ));
            }
            let payload = &frame[WORKER_HEADER_SIZE..];
            let acceptance = self
                .session_guard
                .lock()
                .map_err(|_| io::Error::other("Worker session guard poisoned"))?
                .preview_with_payload(&parsed, payload)
                .map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                })?;

            let binding = match client.active_ingress_binding(&self.config.worker_id, owner_timeout)
            {
                Ok(Some(binding)) => binding,
                _ => {
                    write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Station Runtime has no live ACTIVE Worker binding",
                    ));
                }
            };
            if binding.endpoint_identity() != *expected_identity
                || binding.worker_id() != self.config.worker_id
                || binding.generation() != parsed.station_generation
                || binding.process_identity().pid != actual_pid
                || !crate::process_host::verify_process_start_token(binding.process_identity())
                    .unwrap_or(false)
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime binding, Generation or process identity mismatch",
                ));
            }

            if acceptance.duplicate {
                // The original batch was already admitted; re-read ACTIVE
                // binding above before acknowledging a retransmission.
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Ack, 0, deadline)?;
                return Ok((actual_pid, parsed, acceptance, 0));
            }

            let decoded = match decode_telemetry_batch(
                payload,
                &self.config.source_id,
                parsed.station_generation,
                receive_timestamp_ns,
                server_timestamp_ns,
            ) {
                Ok(items) => items,
                Err(error) => {
                    write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 2, deadline)?;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{error:?}"),
                    ));
                }
            };
            let count = decoded.len();
            let items = decoded
                .into_iter()
                .map(|(point_id, point)| WorkerPoint { point_id, point })
                .collect();
            if client
                .enqueue_authenticated_batch(
                    &self.config.worker_id,
                    binding.clone(),
                    items,
                    owner_timeout,
                )
                .is_err()
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Station Runtime owner rejected telemetry batch",
                ));
            }

            self.session_guard
                .lock()
                .map_err(|_| io::Error::other("Worker session guard poisoned"))?
                .commit_with_payload(&parsed, payload)
                .map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                })?;
            write_delivery_reply(pipe, &parsed, WorkerFrameKind::Ack, 0, deadline)?;
            Ok((actual_pid, parsed, acceptance, count))
        })();
        unsafe { DisconnectNamedPipe(pipe) };
        result
    }

    /// Multiplex the shared Named Pipe channel: telemetry batches are
    /// forwarded to Station ingress, while BACnet Server RPC is dispatched
    /// on the same Station owner and receives a correlated response frame.
    pub fn receive_and_dispatch(
        &self,
        client: &StationRuntimeControlClient,
        expected_identity: &EndpointBindingIdentity,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
        owner_timeout: Duration,
    ) -> io::Result<(u32, WorkerFrameHeader, SequenceAcceptance, usize)> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| io::Error::other("Worker Named Pipe receive lock poisoned"))?;
        let pipe = self.pipe.as_raw_handle() as HANDLE;
        let deadline = Instant::now() + self.config.io_timeout;
        let result = (|| {
            connect_pipe(pipe, deadline)?;
            let mut io = PipeDeadlineIo { pipe, deadline };
            let mut header_bytes = [0u8; WORKER_HEADER_SIZE];
            io.read_exact(&mut header_bytes)?;
            let payload_length =
                u32::from_be_bytes(header_bytes[16..20].try_into().expect("fixed header")) as usize;
            if payload_length > WORKER_MAX_PAYLOAD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Worker Data Plane payload exceeds the protocol maximum",
                ));
            }
            let mut frame = Vec::with_capacity(WORKER_HEADER_SIZE + payload_length);
            frame.extend_from_slice(&header_bytes);
            frame.resize(WORKER_HEADER_SIZE + payload_length, 0);
            io.read_exact(&mut frame[WORKER_HEADER_SIZE..])?;

            let mut actual_pid = 0u32;
            if unsafe { GetNamedPipeClientProcessId(pipe, &mut actual_pid) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if actual_pid != self.config.worker_pid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Named Pipe client PID does not match Supervisor binding",
                ));
            }
            let actual_sid = impersonated_client_sid(pipe)?;
            if !actual_sid.eq_ignore_ascii_case(&self.config.worker_sid) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Named Pipe client SID is not the registered Worker identity",
                ));
            }

            let parsed = validate_worker_frame(&frame).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            if parsed.worker_id != self.config.worker_id
                || !matches!(
                    parsed.kind,
                    WorkerFrameKind::TelemetryBatch
                        | WorkerFrameKind::AppRequest1
                        | WorkerFrameKind::AppRequest2
                )
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 2, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsupported Worker frame for Named Pipe endpoint",
                ));
            }
            let payload = &frame[WORKER_HEADER_SIZE..];
            let acceptance = self
                .session_guard
                .lock()
                .map_err(|_| io::Error::other("Worker session guard poisoned"))?
                .preview_with_payload(&parsed, payload)
                .map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                })?;

            let binding = match client.active_ingress_binding(&self.config.worker_id, owner_timeout)
            {
                Ok(Some(binding)) => binding,
                _ => {
                    write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Station Runtime has no live ACTIVE Worker binding",
                    ));
                }
            };
            if binding.endpoint_identity() != *expected_identity
                || binding.worker_id() != self.config.worker_id
                || binding.generation() != parsed.station_generation
                || binding.process_identity().pid != actual_pid
                || !crate::process_host::verify_process_start_token(binding.process_identity())
                    .unwrap_or(false)
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime binding, Generation or process identity mismatch",
                ));
            }

            if parsed.kind == WorkerFrameKind::TelemetryBatch {
                if acceptance.duplicate {
                    write_delivery_reply(pipe, &parsed, WorkerFrameKind::Ack, 0, deadline)?;
                    return Ok((actual_pid, parsed, acceptance, 0));
                }
                let decoded = match decode_telemetry_batch(
                    payload,
                    &self.config.source_id,
                    parsed.station_generation,
                    receive_timestamp_ns,
                    server_timestamp_ns,
                ) {
                    Ok(items) => items,
                    Err(error) => {
                        write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 2, deadline)?;
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("{error:?}"),
                        ));
                    }
                };
                let count = decoded.len();
                let items = decoded
                    .into_iter()
                    .map(|(point_id, point)| WorkerPoint { point_id, point })
                    .collect();
                if client
                    .enqueue_authenticated_batch(
                        &self.config.worker_id,
                        binding.clone(),
                        items,
                        owner_timeout,
                    )
                    .is_err()
                {
                    write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "Station Runtime owner rejected telemetry batch",
                    ));
                }
                self.session_guard
                    .lock()
                    .map_err(|_| io::Error::other("Worker session guard poisoned"))?
                    .commit_with_payload(&parsed, payload)
                    .map_err(|error| {
                        io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                    })?;
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Ack, 0, deadline)?;
                return Ok((actual_pid, parsed, acceptance, count));
            }

            if parsed.kind == WorkerFrameKind::AppRequest2 {
                let mut response_cache = self
                    .app_response_cache
                    .lock()
                    .map_err(|_| io::Error::other("BACnet RPC response cache poisoned"))?;
                if acceptance.duplicate {
                    let mut output = PipeDeadlineIo { pipe, deadline };
                    if !write_cached_app_response(
                        &response_cache,
                        &parsed,
                        WorkerFrameKind::AppResponse2,
                        &mut output,
                    )? {
                        write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 5, deadline)?;
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "duplicate BACnet COV RPC has no matching cached response",
                        ));
                    }
                    return Ok((actual_pid, parsed, acceptance, 1));
                }
                let request: crate::bacnet_server_rpc::BacnetCovDeliveryRequest =
                    serde_json::from_slice(payload).map_err(|error| {
                        io::Error::new(io::ErrorKind::InvalidData, error.to_string())
                    })?;
                if request.validate().is_err()
                    || request.station_generation != parsed.station_generation
                    || request.worker_epoch != binding.epoch()
                {
                    write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "BACnet COV delivery RPC does not match the active Worker fence",
                    ));
                }
                use crate::bacnet_server_rpc::BacnetCovDeliveryAction;
                let lease = match request.action {
                    BacnetCovDeliveryAction::Claim => client
                        .claim_next_bacnet_cov_delivery(
                            binding.clone(),
                            request.lease_ms.unwrap_or_default(),
                            owner_timeout,
                        )
                        .map_err(|error| {
                            io::Error::new(io::ErrorKind::PermissionDenied, format!("{error:?}"))
                        })?,
                    BacnetCovDeliveryAction::Complete => {
                        client
                            .complete_bacnet_cov_delivery(
                                binding.clone(),
                                request.delivery_id.unwrap_or_default(),
                                owner_timeout,
                            )
                            .map_err(|error| {
                                io::Error::new(
                                    io::ErrorKind::PermissionDenied,
                                    format!("{error:?}"),
                                )
                            })?;
                        None
                    }
                    BacnetCovDeliveryAction::Fail => {
                        client
                            .fail_bacnet_cov_delivery(
                                binding.clone(),
                                request.delivery_id.unwrap_or_default(),
                                owner_timeout,
                            )
                            .map_err(|error| {
                                io::Error::new(
                                    io::ErrorKind::PermissionDenied,
                                    format!("{error:?}"),
                                )
                            })?;
                        None
                    }
                };
                let response = crate::bacnet_server_rpc::BacnetCovDeliveryResponse {
                    schema_version:
                        crate::bacnet_server_rpc::BACNET_COV_DELIVERY_RPC_SCHEMA_VERSION,
                    rpc_id: request.rpc_id.clone(),
                    action: request.action,
                    station_generation: request.station_generation,
                    worker_epoch: request.worker_epoch,
                    lease,
                };
                response.validate_for(&request).map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                })?;
                let response_payload = serde_json::to_vec(&response).map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
                })?;
                if response_payload.len() > WORKER_MAX_PAYLOAD_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "BACnet COV delivery response exceeds Worker frame limit",
                    ));
                }
                let mut reply = vec![0u8; WORKER_HEADER_SIZE + response_payload.len()];
                reply[0..4].copy_from_slice(&WORKER_FRAME_MAGIC.to_be_bytes());
                reply[4..6].copy_from_slice(&WORKER_PROTOCOL_MAJOR.to_be_bytes());
                reply[6..8].copy_from_slice(&WORKER_PROTOCOL_MINOR.to_be_bytes());
                reply[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
                reply[10..12]
                    .copy_from_slice(&(WorkerFrameKind::AppResponse2 as u16).to_be_bytes());
                reply[16..20].copy_from_slice(&(response_payload.len() as u32).to_be_bytes());
                reply[20..20 + parsed.worker_id.len()].copy_from_slice(parsed.worker_id.as_bytes());
                reply[84..92].copy_from_slice(&parsed.station_generation.to_be_bytes());
                reply[92..100].copy_from_slice(&parsed.sequence.to_be_bytes());
                reply[100..108].copy_from_slice(&parsed.correlation_id.to_be_bytes());
                reply[WORKER_HEADER_SIZE..].copy_from_slice(&response_payload);
                validate_worker_frame(&reply).map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                })?;
                self.session_guard
                    .lock()
                    .map_err(|_| io::Error::other("Worker session guard poisoned"))?
                    .commit_with_payload(&parsed, payload)
                    .map_err(|error| {
                        io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                    })?;
                response_cache.insert(
                    parsed.sequence,
                    (
                        parsed.correlation_id,
                        WorkerFrameKind::AppResponse2,
                        response_payload.clone(),
                    ),
                );
                while response_cache.len() > 4096 {
                    if let Some(oldest) = response_cache.keys().next().copied() {
                        response_cache.remove(&oldest);
                    } else {
                        break;
                    }
                }
                drop(response_cache);
                let mut output = PipeDeadlineIo { pipe, deadline };
                output.write_all(&reply)?;
                return Ok((actual_pid, parsed, acceptance, 1));
            }

            let mut response_cache = self
                .app_response_cache
                .lock()
                .map_err(|_| io::Error::other("BACnet RPC response cache poisoned"))?;
            if acceptance.duplicate {
                let mut output = PipeDeadlineIo { pipe, deadline };
                if !write_cached_app_response(
                    &response_cache,
                    &parsed,
                    WorkerFrameKind::AppResponse1,
                    &mut output,
                )? {
                    write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 5, deadline)?;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "duplicate BACnet RPC has no matching cached response",
                    ));
                }
                return Ok((actual_pid, parsed, acceptance, 1));
            }
            let request: crate::bacnet_server_rpc::BacnetServerRpcRequest =
                serde_json::from_slice(payload).map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
                })?;
            if request.validate().is_err()
                || request.station_generation != parsed.station_generation
                || request.worker_epoch != binding.epoch()
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "BACnet RPC does not match the active Worker fence",
                ));
            }
            let response = client
                .dispatch_bacnet_server_rpc(request.clone(), binding, owner_timeout)
                .map_err(|error| {
                    io::Error::new(io::ErrorKind::PermissionDenied, format!("{error:?}"))
                })?;
            response.validate_for(&request).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            let response_payload = serde_json::to_vec(&response)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
            if response_payload.len() > WORKER_MAX_PAYLOAD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "BACnet RPC response exceeds Worker frame limit",
                ));
            }
            let mut reply = vec![0u8; WORKER_HEADER_SIZE + response_payload.len()];
            reply[0..4].copy_from_slice(&WORKER_FRAME_MAGIC.to_be_bytes());
            reply[4..6].copy_from_slice(&WORKER_PROTOCOL_MAJOR.to_be_bytes());
            reply[6..8].copy_from_slice(&WORKER_PROTOCOL_MINOR.to_be_bytes());
            reply[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
            reply[10..12].copy_from_slice(&(WorkerFrameKind::AppResponse1 as u16).to_be_bytes());
            reply[16..20].copy_from_slice(&(response_payload.len() as u32).to_be_bytes());
            reply[20..20 + parsed.worker_id.len()].copy_from_slice(parsed.worker_id.as_bytes());
            reply[84..92].copy_from_slice(&parsed.station_generation.to_be_bytes());
            reply[92..100].copy_from_slice(&parsed.sequence.to_be_bytes());
            reply[100..108].copy_from_slice(&parsed.correlation_id.to_be_bytes());
            reply[WORKER_HEADER_SIZE..].copy_from_slice(&response_payload);
            validate_worker_frame(&reply).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            self.session_guard
                .lock()
                .map_err(|_| io::Error::other("Worker session guard poisoned"))?
                .commit_with_payload(&parsed, payload)
                .map_err(|error| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                })?;
            response_cache.insert(
                parsed.sequence,
                (
                    parsed.correlation_id,
                    WorkerFrameKind::AppResponse1,
                    response_payload.clone(),
                ),
            );
            while response_cache.len() > 4096 {
                if let Some(oldest) = response_cache.keys().next().copied() {
                    response_cache.remove(&oldest);
                } else {
                    break;
                }
            }
            drop(response_cache);
            let mut output = PipeDeadlineIo { pipe, deadline };
            output.write_all(&reply)?;
            Ok((actual_pid, parsed, acceptance, 1))
        })();
        unsafe { DisconnectNamedPipe(pipe) };
        result
    }

    /// Legacy unbound receive is retained for isolated transport tests only.
    #[cfg(test)]
    pub fn receive_and_enqueue(
        &self,
        hub: &mut WorkerIngressHub,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
    ) -> io::Result<(u32, WorkerFrameHeader, SequenceAcceptance, usize)> {
        let _serial = self
            .receive_lock
            .lock()
            .map_err(|_| io::Error::other("Worker Named Pipe receive lock poisoned"))?;
        let result = self.receive_inner(hub, receive_timestamp_ns, server_timestamp_ns, None);
        unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle() as HANDLE) };
        result
    }

    fn receive_inner(
        &self,
        hub: &mut WorkerIngressHub,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
        mut admission: Option<(&mut StationRuntime, &TrustedWorkerIngressBinding, u64)>,
    ) -> io::Result<(u32, WorkerFrameHeader, SequenceAcceptance, usize)> {
        let pipe = self.pipe.as_raw_handle() as HANDLE;
        let deadline = Instant::now() + self.config.io_timeout;
        connect_pipe(pipe, deadline)?;

        // Read a bounded frame before impersonation; do not parse or dispatch
        // until both kernel PID and impersonated TokenUser SID are verified.
        let mut io = PipeDeadlineIo { pipe, deadline };
        let mut header_bytes = [0u8; WORKER_HEADER_SIZE];
        io.read_exact(&mut header_bytes)?;
        let payload_length =
            u32::from_be_bytes(header_bytes[16..20].try_into().expect("fixed header")) as usize;
        if payload_length > WORKER_MAX_PAYLOAD_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Worker Data Plane payload exceeds the protocol maximum",
            ));
        }
        let mut frame = Vec::with_capacity(WORKER_HEADER_SIZE + payload_length);
        frame.extend_from_slice(&header_bytes);
        frame.resize(WORKER_HEADER_SIZE + payload_length, 0);
        io.read_exact(&mut frame[WORKER_HEADER_SIZE..])?;

        let mut actual_pid = 0u32;
        if unsafe { GetNamedPipeClientProcessId(pipe, &mut actual_pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if actual_pid != self.config.worker_pid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Named Pipe client PID does not match Supervisor binding",
            ));
        }
        let actual_sid = impersonated_client_sid(pipe)?;
        if !actual_sid.eq_ignore_ascii_case(&self.config.worker_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Named Pipe client SID is not the registered Worker identity",
            ));
        }

        let parsed = validate_worker_frame(&frame)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        if parsed.worker_id != self.config.worker_id {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Worker ID does not match the endpoint binding",
            ));
        }
        if parsed.kind != WorkerFrameKind::TelemetryBatch {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "only TELEMETRY_BATCH is accepted by the telemetry endpoint",
            ));
        }
        let payload = &frame[WORKER_HEADER_SIZE..];
        let acceptance = self
            .session_guard
            .lock()
            .map_err(|_| io::Error::other("Worker session guard poisoned"))?
            .preview_with_payload(&parsed, payload)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;

        if let Some((runtime, binding, now_monotonic_ms)) = admission.as_mut() {
            if binding.worker_id() != self.config.worker_id
                || binding.generation() != parsed.station_generation
                || binding.process_identity().pid != actual_pid
                || !crate::process_host::verify_process_start_token(binding.process_identity())
                    .unwrap_or(false)
                || !runtime.validate_worker_ingress_binding(binding, *now_monotonic_ms)
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime rejected Worker binding, Generation, process identity or lease",
                ));
            }
        } else {
            #[cfg(not(test))]
            {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 3, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "unbound Worker telemetry is disabled",
                ));
            }
        }

        if acceptance.duplicate {
            // Revalidate ACTIVE binding/lease above before acknowledging a retry.
            write_delivery_reply(pipe, &parsed, WorkerFrameKind::Ack, 0, deadline)?;
            return Ok((actual_pid, parsed, acceptance, 0));
        }

        let decoded = match decode_telemetry_batch(
            payload,
            &self.config.source_id,
            parsed.station_generation,
            receive_timestamp_ns,
            server_timestamp_ns,
        ) {
            Ok(items) => items,
            Err(error) => {
                write_delivery_reply(pipe, &parsed, WorkerFrameKind::Nack, 2, deadline)?;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{error:?}"),
                ));
            }
        };
        let count = decoded.len();
        let items = decoded
            .into_iter()
            .map(|(point_id, point)| WorkerPoint { point_id, point })
            .collect();
        let enqueue_result = if let Some((_, binding, _)) = admission.as_ref() {
            hub.enqueue_trusted_batch(binding, items, receive_timestamp_ns)
        } else {
            #[cfg(test)]
            {
                hub.enqueue_batch(&self.config.worker_id, items)
            }
            #[cfg(not(test))]
            {
                Err(WorkerIngressError::InvalidSessionBinding)
            }
        };
        if let Err(error) = enqueue_result {
            write_delivery_reply(
                pipe,
                &parsed,
                WorkerFrameKind::Nack,
                ingress_nack_code(&error),
                deadline,
            )?;
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("{error:?}"),
            ));
        }

        self.session_guard
            .lock()
            .map_err(|_| io::Error::other("Worker session guard poisoned"))?
            .commit_with_payload(&parsed, payload)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        write_delivery_reply(pipe, &parsed, WorkerFrameKind::Ack, 0, deadline)?;
        Ok((actual_pid, parsed, acceptance, count))
    }

    pub fn worker_id(&self) -> &str {
        &self.config.worker_id
    }

    pub fn sequence_diagnostics(&self) -> io::Result<WorkerSequenceDiagnostics> {
        self.session_guard
            .lock()
            .map(|guard| guard.diagnostics())
            .map_err(|_| io::Error::other("Worker session guard poisoned"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerNamedPipeReconcileOutcome {
    Inactive,
    Bound,
    Rebound,
    Unbound,
    Unchanged,
}

#[derive(Clone, Debug)]
pub struct WorkerNamedPipeRegistrationConfig {
    pub source_id: String,
    pub pipe_name: String,
    pub host_sid: String,
    pub worker_sid: String,
    pub io_timeout: Duration,
}

struct WorkerNamedPipeRegistration {
    source_id: String,
    pipe_name: String,
    host_sid: String,
    worker_sid: String,
    io_timeout: Duration,
}

struct ActiveWorkerNamedPipeEndpoint {
    endpoint: Arc<WorkerNamedPipeEndpoint>,
    pid: u32,
    generation: u64,
    binding_identity: Option<EndpointBindingIdentity>,
}

/// Single-owner endpoint registry. It mirrors only Station Runtime's ACTIVE
/// binding; it never starts/stops Workers or reads Supervisor process state.
pub struct WorkerNamedPipeEndpointManager {
    registrations: BTreeMap<String, WorkerNamedPipeRegistration>,
    endpoints: BTreeMap<String, ActiveWorkerNamedPipeEndpoint>,
    arm_states: BTreeMap<String, EndpointArmState>,
}

/// Host Control adapter over the single-owner Named Pipe endpoint registry.
/// The registry must be pre-registered by the Station Runtime owner.
type WorkerNamedPipePump = (Arc<AtomicBool>, JoinHandle<()>);
type WorkerNamedPipePumpRegistry = Arc<Mutex<BTreeMap<String, WorkerNamedPipePump>>>;

fn stop_named_pipe_pump(
    pumps: &WorkerNamedPipePumpRegistry,
    worker_id: &str,
) -> Result<(), &'static str> {
    let pump = pumps
        .lock()
        .map_err(|_| "named_pipe_receive_pump_registry_poisoned")?
        .remove(worker_id);
    if let Some((stop, thread)) = pump {
        stop.store(true, Ordering::Release);
        thread
            .join()
            .map_err(|_| "named_pipe_receive_pump_thread_panicked")?;
    }
    Ok(())
}

pub struct WorkerNamedPipeDataPlaneEndpointAdapter {
    manager: Arc<Mutex<WorkerNamedPipeEndpointManager>>,
    station_client: Option<StationRuntimeControlClient>,
    committed: Mutex<BTreeMap<String, Box<dyn DataPlaneEndpointLease>>>,
    pumps: WorkerNamedPipePumpRegistry,
}

struct WorkerNamedPipeDataPlaneEndpointLease {
    manager: Arc<Mutex<WorkerNamedPipeEndpointManager>>,
    pumps: WorkerNamedPipePumpRegistry,
    worker_id: String,
    identity: EndpointBindingIdentity,
    descriptor: serde_json::Value,
}

impl DataPlaneEndpointLease for WorkerNamedPipeDataPlaneEndpointLease {
    fn descriptor(&self) -> serde_json::Value {
        self.descriptor.clone()
    }

    fn cleanup(self: Box<Self>) -> Result<(), &'static str> {
        let pump_result = stop_named_pipe_pump(&self.pumps, &self.worker_id);
        let revoke_result = self
            .manager
            .lock()
            .map_err(|_| "named_pipe_endpoint_manager_poisoned")?
            .revoke(&self.worker_id, &self.identity)
            .map_err(|_| "named_pipe_endpoint_revoke_failed");
        pump_result?;
        revoke_result?;
        Ok(())
    }
}

impl WorkerNamedPipeDataPlaneEndpointAdapter {
    pub fn new(manager: Arc<Mutex<WorkerNamedPipeEndpointManager>>) -> Self {
        Self {
            manager,
            station_client: None,
            committed: Mutex::new(BTreeMap::new()),
            pumps: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn new_with_station_client(
        manager: Arc<Mutex<WorkerNamedPipeEndpointManager>>,
        station_client: StationRuntimeControlClient,
    ) -> Self {
        Self {
            manager,
            station_client: Some(station_client),
            committed: Mutex::new(BTreeMap::new()),
            pumps: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }
}

impl Drop for WorkerNamedPipeDataPlaneEndpointAdapter {
    fn drop(&mut self) {
        let pumps = self
            .pumps
            .lock()
            .map(|mut pumps| std::mem::take(&mut *pumps))
            .unwrap_or_default();
        for (stop, _) in pumps.values() {
            stop.store(true, Ordering::Release);
        }
        for (_, thread) in pumps.into_values() {
            let _ = thread.join();
        }
    }
}

impl DataPlaneEndpointManager for WorkerNamedPipeDataPlaneEndpointAdapter {
    fn prepare_endpoint_config(
        &self,
        worker_id: &str,
        source_id: &str,
        process_identity: &crate::control_sync::ProcessIdentity,
    ) -> Result<(), &'static str> {
        let worker_sid = crate::process_host::process_user_sid(process_identity)
            .map_err(|_| "named_pipe_worker_token_sid_unavailable")?;
        let host_sid =
            current_process_sid().map_err(|_| "named_pipe_host_token_sid_unavailable")?;
        let config = WorkerNamedPipeRegistrationConfig {
            source_id: source_id.to_owned(),
            pipe_name: format!(r"\\.\pipe\avic-worker-{worker_id}"),
            host_sid,
            worker_sid,
            io_timeout: Duration::from_secs(5),
        };
        self.manager
            .lock()
            .map_err(|_| "named_pipe_endpoint_manager_poisoned")?
            .register_endpoint_config(worker_id, config)
            .map_err(|_| "named_pipe_endpoint_config_registration_failed")
    }

    fn release_endpoint_config(&self, worker_id: &str) -> Result<(), &'static str> {
        self.manager
            .lock()
            .map_err(|_| "named_pipe_endpoint_manager_poisoned")?
            .unregister_endpoint_config(worker_id)
            .map_err(|_| "named_pipe_endpoint_config_release_failed")
    }

    fn create_and_arm_endpoint(
        &self,
        prepared: &PreparedWorkerInstance,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Result<Box<dyn DataPlaneEndpointLease>, &'static str> {
        if self
            .committed
            .lock()
            .map_err(|_| "named_pipe_endpoint_lease_map_poisoned")?
            .contains_key(&prepared.spec.id)
            || self
                .pumps
                .lock()
                .map_err(|_| "named_pipe_receive_pump_registry_poisoned")?
                .contains_key(&prepared.spec.id)
        {
            return Err("named_pipe_previous_endpoint_lease_not_released");
        }
        let mut manager = self
            .manager
            .lock()
            .map_err(|_| "named_pipe_endpoint_manager_poisoned")?;
        manager
            .create_and_arm_endpoint(
                &prepared.spec.id,
                prepared.artifact_generation,
                runtime_generation,
                binding,
                now_monotonic_ms,
            )
            .map_err(|_| "named_pipe_endpoint_activation_failed")?;
        let descriptor = match manager.active_data_plane_descriptor(
            &prepared.spec.id,
            prepared.artifact_generation,
            runtime_generation,
            binding,
            now_monotonic_ms,
        ) {
            Some(descriptor) => descriptor,
            None => {
                let identity = binding.endpoint_identity();
                let _ = manager.revoke(&prepared.spec.id, &identity);
                return Err("named_pipe_endpoint_descriptor_unavailable");
            }
        };
        let endpoint = manager
            .endpoints
            .get(&prepared.spec.id)
            .map(|active| active.endpoint.clone())
            .ok_or("named_pipe_listener_unavailable")?;
        drop(manager);

        let identity = binding.endpoint_identity();
        if let Some(client) = self.station_client.clone() {
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = stop.clone();
            let pump_identity = identity.clone();
            let worker_id = prepared.spec.id.clone();
            let thread = match std::thread::Builder::new()
                .name(format!("avic-bacnet-pipe-{worker_id}"))
                .spawn(move || {
                    while !thread_stop.load(Ordering::Acquire) {
                        let now_ns = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos()
                            .min(u64::MAX as u128) as u64;
                        match endpoint.receive_and_dispatch(
                            &client,
                            &pump_identity,
                            now_ns,
                            now_ns,
                            Duration::from_secs(5),
                        ) {
                            Ok(_) => {}
                            Err(error)
                                if error.kind() == io::ErrorKind::TimedOut
                                    || error.kind() == io::ErrorKind::WouldBlock => {}
                            Err(_) => std::thread::sleep(Duration::from_millis(10)),
                        }
                    }
                }) {
                Ok(thread) => thread,
                Err(_) => {
                    let _ = self
                        .manager
                        .lock()
                        .map_err(|_| "named_pipe_endpoint_manager_poisoned")?
                        .revoke(&prepared.spec.id, &identity);
                    return Err("named_pipe_receive_pump_start_failed");
                }
            };
            let mut pumps = self
                .pumps
                .lock()
                .map_err(|_| "named_pipe_receive_pump_registry_poisoned")?;
            if pumps.contains_key(&prepared.spec.id) {
                stop.store(true, Ordering::Release);
                let _ = thread.join();
                let _ = self
                    .manager
                    .lock()
                    .map_err(|_| "named_pipe_endpoint_manager_poisoned")?
                    .revoke(&prepared.spec.id, &identity);
                return Err("named_pipe_receive_pump_already_registered");
            }
            pumps.insert(prepared.spec.id.clone(), (stop, thread));
        }
        Ok(Box::new(WorkerNamedPipeDataPlaneEndpointLease {
            manager: self.manager.clone(),
            pumps: self.pumps.clone(),
            worker_id: prepared.spec.id.clone(),
            identity,
            descriptor,
        }))
    }

    fn disarm(&self, worker_id: &str) -> Result<(), &'static str> {
        let pump_result = stop_named_pipe_pump(&self.pumps, worker_id);
        self.manager
            .lock()
            .map_err(|_| "named_pipe_endpoint_manager_poisoned")?
            .disarm(worker_id);
        self.committed
            .lock()
            .map_err(|_| "named_pipe_endpoint_lease_map_poisoned")?
            .remove(worker_id);
        pump_result
    }

    fn revoke(
        &self,
        worker_id: &str,
        identity: &EndpointBindingIdentity,
    ) -> Result<(), &'static str> {
        let pump_result = stop_named_pipe_pump(&self.pumps, worker_id);
        let revoke_result = self
            .manager
            .lock()
            .map_err(|_| "named_pipe_endpoint_manager_poisoned")?
            .revoke(worker_id, identity)
            .map_err(|_| "named_pipe_endpoint_revoke_failed");
        self.committed
            .lock()
            .map_err(|_| "named_pipe_endpoint_lease_map_poisoned")?
            .remove(worker_id);
        pump_result?;
        revoke_result?;
        Ok(())
    }

    fn commit(&self, worker_id: &str, lease: Box<dyn DataPlaneEndpointLease>) {
        self.committed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(worker_id.to_owned(), lease);
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn is_valid_worker_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() < crate::worker_contract::WORKER_ID_CAPACITY
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

impl WorkerNamedPipeEndpointManager {
    pub fn new() -> Self {
        Self {
            registrations: BTreeMap::new(),
            endpoints: BTreeMap::new(),
            arm_states: BTreeMap::new(),
        }
    }

    /// Install only the immutable OS endpoint configuration. The Worker lane
    /// must already have been admitted by the Station Runtime owner. This
    /// crate-private Host path never creates an ingress lane or grants authority.
    pub(crate) fn register_endpoint_config(
        &mut self,
        worker_id: &str,
        config: WorkerNamedPipeRegistrationConfig,
    ) -> io::Result<()> {
        let WorkerNamedPipeRegistrationConfig {
            source_id,
            pipe_name,
            host_sid,
            worker_sid,
            io_timeout,
        } = config;
        let expected_pipe = format!(r"\\.\pipe\avic-worker-{worker_id}");
        if !is_valid_worker_id(worker_id)
            || pipe_name != expected_pipe
            || source_id.trim().is_empty()
            || source_id.len() > 128
            || !valid_sid(&host_sid)
            || !valid_sid(&worker_sid)
            || io_timeout.is_zero()
            || io_timeout > Duration::from_secs(60)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Worker Named Pipe endpoint registration",
            ));
        }
        if self.registrations.contains_key(worker_id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Worker Named Pipe is already registered",
            ));
        }
        self.arm_states
            .entry(worker_id.to_owned())
            .or_insert_with(EndpointArmState::disarmed);
        self.registrations.insert(
            worker_id.to_owned(),
            WorkerNamedPipeRegistration {
                source_id,
                pipe_name,
                host_sid,
                worker_sid,
                io_timeout,
            },
        );
        Ok(())
    }

    /// Release only the immutable OS endpoint configuration. Preserve arm-state
    /// fencing so a later registration cannot reset the last accepted epoch.
    pub(crate) fn unregister_endpoint_config(&mut self, worker_id: &str) -> io::Result<()> {
        if !is_valid_worker_id(worker_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Worker ID",
            ));
        }
        if self.endpoints.contains_key(worker_id) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Worker Named Pipe endpoint is still active",
            ));
        }
        self.registrations.remove(worker_id);
        Ok(())
    }

    pub fn register_worker(
        &mut self,
        hub: &mut WorkerIngressHub,
        approval: DriverAdmissionApproval,
        config: WorkerNamedPipeRegistrationConfig,
        allowed_point_ids: impl IntoIterator<Item = String>,
    ) -> io::Result<()> {
        let worker_id = approval.worker_id().to_owned();
        let WorkerNamedPipeRegistrationConfig {
            source_id,
            pipe_name,
            host_sid,
            worker_sid,
            io_timeout,
        } = config;
        let expected_pipe = format!(r"\\.\pipe\avic-worker-{worker_id}");
        if pipe_name != expected_pipe
            || source_id.trim().is_empty()
            || source_id.len() > 128
            || !valid_sid(&host_sid)
            || !valid_sid(&worker_sid)
            || io_timeout.is_zero()
            || io_timeout > Duration::from_secs(60)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Worker Named Pipe registration",
            ));
        }
        if self.registrations.contains_key(&worker_id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Worker Named Pipe is already registered",
            ));
        }
        hub.register_worker_with_point_allowlist(approval, source_id.clone(), allowed_point_ids)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, format!("{error:?}")))?;
        self.arm_states
            .insert(worker_id.clone(), EndpointArmState::disarmed());
        self.registrations.insert(
            worker_id,
            WorkerNamedPipeRegistration {
                source_id,
                pipe_name,
                host_sid,
                worker_sid,
                io_timeout,
            },
        );
        Ok(())
    }

    /// Register the Worker lane through the Station Runtime owner. This
    /// endpoint manager does not receive a mutable WorkerIngressHub.
    pub fn register_worker_with_owner(
        &mut self,
        client: &StationRuntimeControlClient,
        approval: DriverAdmissionApproval,
        config: WorkerNamedPipeRegistrationConfig,
        allowed_point_ids: Vec<String>,
        owner_timeout: Duration,
    ) -> io::Result<()> {
        let worker_id = approval.worker_id().to_owned();
        let WorkerNamedPipeRegistrationConfig {
            source_id,
            pipe_name,
            host_sid,
            worker_sid,
            io_timeout,
        } = config;
        let expected_pipe = format!(r"\\.\pipe\avic-worker-{worker_id}");
        if pipe_name != expected_pipe
            || source_id.trim().is_empty()
            || source_id.len() > 128
            || !valid_sid(&host_sid)
            || !valid_sid(&worker_sid)
            || io_timeout.is_zero()
            || io_timeout > Duration::from_secs(60)
            || owner_timeout.is_zero()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Worker Named Pipe registration",
            ));
        }
        if self.registrations.contains_key(&worker_id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Worker Named Pipe is already registered",
            ));
        }
        client
            .register_worker_lane(
                approval,
                source_id.clone(),
                allowed_point_ids,
                owner_timeout,
            )
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("Station Runtime rejected Worker lane registration: {error:?}"),
                )
            })?;
        self.arm_states
            .insert(worker_id.clone(), EndpointArmState::disarmed());
        self.registrations.insert(
            worker_id,
            WorkerNamedPipeRegistration {
                source_id,
                pipe_name,
                host_sid,
                worker_sid,
                io_timeout,
            },
        );
        Ok(())
    }

    /// Build the Host-owned Named Pipe client descriptor for one Worker
    /// Generation. The C client verifies both server PID and TokenUser SID.
    pub fn client_descriptor(
        &self,
        worker_id: &str,
        generation: u64,
        connect_timeout: Duration,
    ) -> io::Result<serde_json::Value> {
        let registration = self
            .registrations
            .get(worker_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Worker is not registered"))?;
        if generation == 0 || connect_timeout.is_zero() || connect_timeout > Duration::from_secs(60)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Worker Generation or Named Pipe connect timeout",
            ));
        }
        let actual_host_sid = current_process_sid()?;
        if !actual_host_sid.eq_ignore_ascii_case(&registration.host_sid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Named Pipe descriptor host SID does not match current Runtime process",
            ));
        }
        let connect_timeout_ms = u32::try_from(connect_timeout.as_millis())
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid connect timeout")
            })?;
        let io_timeout_ms = u32::try_from(registration.io_timeout.as_millis())
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid I/O timeout"))?;
        Ok(serde_json::json!({
            "endpoint": registration.pipe_name,
            "expected_server_pid": std::process::id(),
            "expected_server_sid": actual_host_sid,
            "connect_timeout_ms": connect_timeout_ms,
            "io_timeout_ms": io_timeout_ms,
            "worker_id": worker_id,
            "generation": generation,
        }))
    }

    #[cfg(test)]
    fn reconcile(
        &mut self,
        binding: &WorkerRuntimeBinding,
    ) -> io::Result<WorkerNamedPipeReconcileOutcome> {
        let registration = self.registrations.get(&binding.worker_id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Worker Named Pipe registration not found",
            )
        })?;
        let Some(pid) = binding
            .pid
            .filter(|_| binding.lifecycle_state == WorkerLifecycleState::Ready)
        else {
            let removed = self.endpoints.remove(&binding.worker_id).is_some();
            return Ok(if removed {
                WorkerNamedPipeReconcileOutcome::Unbound
            } else {
                WorkerNamedPipeReconcileOutcome::Inactive
            });
        };
        if let Some(current) = self.endpoints.get(&binding.worker_id) {
            if current.pid == pid && current.generation == binding.generation {
                return Ok(WorkerNamedPipeReconcileOutcome::Unchanged);
            }
        }
        let was_active = self.endpoints.remove(&binding.worker_id).is_some();
        let endpoint = WorkerNamedPipeEndpoint::bind(WorkerNamedPipeConfig {
            pipe_name: registration.pipe_name.clone(),
            host_sid: registration.host_sid.clone(),
            worker_sid: registration.worker_sid.clone(),
            worker_pid: pid,
            worker_id: binding.worker_id.clone(),
            source_id: registration.source_id.clone(),
            station_generation: binding.generation,
            io_timeout: registration.io_timeout,
        })?;
        self.endpoints.insert(
            binding.worker_id.clone(),
            ActiveWorkerNamedPipeEndpoint {
                endpoint: Arc::new(endpoint),
                pid,
                generation: binding.generation,
                binding_identity: None,
            },
        );
        Ok(if was_active {
            WorkerNamedPipeReconcileOutcome::Rebound
        } else {
            WorkerNamedPipeReconcileOutcome::Bound
        })
    }

    /// Reconcile endpoints solely from Station Runtime's authenticated
    /// ACTIVE binding snapshot. No direct Supervisor reference enters the
    /// telemetry endpoint manager.
    pub fn reconcile_from_runtime(
        &mut self,
        runtime: &StationRuntime,
        now_monotonic_ms: u64,
    ) -> Vec<(String, io::Result<WorkerNamedPipeReconcileOutcome>)> {
        let worker_ids: Vec<String> = self.registrations.keys().cloned().collect();
        worker_ids
            .into_iter()
            .map(|worker_id| {
                let result = match runtime
                    .active_worker_ingress_binding(&worker_id, now_monotonic_ms)
                {
                    Some(binding) => {
                        if !crate::process_host::verify_process_identity(binding.process_identity())
                            .unwrap_or(false)
                        {
                            self.deactivate(&worker_id);
                            Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "Station Runtime process identity no longer matches the OS process",
                            ))
                        } else {
                            self.reconcile_active(&worker_id, &binding, now_monotonic_ms)
                        }
                    }
                    None => {
                        self.deactivate(&worker_id);
                        Ok(WorkerNamedPipeReconcileOutcome::Inactive)
                    }
                };
                (worker_id, result)
            })
            .collect()
    }

    /// Reconcile endpoints using only opaque ACTIVE snapshots from the
    /// Station Runtime owner; no mutable Runtime reference enters this manager.
    pub fn reconcile_from_owner(
        &mut self,
        client: &StationRuntimeControlClient,
        owner_timeout: Duration,
        now_monotonic_ms: u64,
    ) -> Vec<(String, io::Result<WorkerNamedPipeReconcileOutcome>)> {
        let worker_ids: Vec<String> = self.registrations.keys().cloned().collect();
        worker_ids
            .into_iter()
            .map(|worker_id| {
                let result = match client.active_ingress_binding(&worker_id, owner_timeout) {
                    Ok(Some(binding)) => {
                        if !crate::process_host::verify_process_identity(binding.process_identity())
                            .unwrap_or(false)
                        {
                            self.deactivate(&worker_id);
                            Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "Station Runtime process identity no longer matches the OS process",
                            ))
                        } else {
                            self.reconcile_active(&worker_id, &binding, now_monotonic_ms)
                        }
                    }
                    Ok(None) => {
                        self.deactivate(&worker_id);
                        Ok(WorkerNamedPipeReconcileOutcome::Inactive)
                    }
                    Err(error) => {
                        self.deactivate(&worker_id);
                        Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            format!("Station Runtime owner unavailable: {error:?}"),
                        ))
                    }
                };
                (worker_id, result)
            })
            .collect()
    }

    /// Initial arm: only an untouched Disarmed registration can be armed.
    /// The binding is minted by Station Runtime only after READY and ACTIVE lease.
    /// Create and arm the Named Pipe listener only for the exact artifact and
    /// Runtime generations activated by Station Runtime.
    pub fn create_and_arm_endpoint(
        &mut self,
        worker_id: &str,
        artifact_generation: u64,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> io::Result<WorkerNamedPipeReconcileOutcome> {
        binding
            .validate_endpoint_activation(
                worker_id,
                artifact_generation,
                runtime_generation,
                now_monotonic_ms,
            )
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("endpoint activation rejected: {error:?}"),
                )
            })?;
        let restart = matches!(
            self.arm_states.get(worker_id),
            Some(EndpointArmState::Revoked(_))
                | Some(EndpointArmState::Disarmed {
                    last_binding: Some(_)
                })
        );
        if restart {
            self.rearm_for_new_session(worker_id, binding, now_monotonic_ms)
        } else {
            self.arm(worker_id, binding, now_monotonic_ms)
        }
    }

    /// Restart path. A previous endpoint identity must be revoked/disarmed and
    /// the new binding must carry a strictly newer Runtime generation.
    pub fn rearm_endpoint_for_new_session(
        &mut self,
        worker_id: &str,
        artifact_generation: u64,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> io::Result<WorkerNamedPipeReconcileOutcome> {
        binding
            .validate_endpoint_activation(
                worker_id,
                artifact_generation,
                runtime_generation,
                now_monotonic_ms,
            )
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("endpoint rearm rejected: {error:?}"),
                )
            })?;
        self.rearm_for_new_session(worker_id, binding, now_monotonic_ms)
    }

    pub fn arm(
        &mut self,
        worker_id: &str,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> io::Result<WorkerNamedPipeReconcileOutcome> {
        if !matches!(
            self.arm_states.get(worker_id),
            Some(EndpointArmState::Disarmed { last_binding: None })
        ) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "endpoint requires explicit new-session rearm",
            ));
        }
        if !crate::process_host::verify_process_identity(binding.process_identity())
            .unwrap_or(false)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Worker process identity is not live",
            ));
        }
        self.reconcile_active(worker_id, binding, now_monotonic_ms)
    }

    /// Restart arm: requires a different session/process and a strictly newer epoch.
    pub fn rearm_for_new_session(
        &mut self,
        worker_id: &str,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> io::Result<WorkerNamedPipeReconcileOutcome> {
        if !matches!(
            self.arm_states.get(worker_id),
            Some(EndpointArmState::Revoked(_))
                | Some(EndpointArmState::Disarmed {
                    last_binding: Some(_)
                })
        ) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "endpoint requires explicit new-session rearm",
            ));
        }
        if !crate::process_host::verify_process_identity(binding.process_identity())
            .unwrap_or(false)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Worker process identity is not live",
            ));
        }
        self.reconcile_active(worker_id, binding, now_monotonic_ms)
    }

    /// Build the exact Worker configure descriptor only for the endpoint
    /// currently armed to this ACTIVE Runtime binding.
    pub fn active_data_plane_descriptor(
        &self,
        worker_id: &str,
        artifact_generation: u64,
        runtime_generation: u64,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> Option<serde_json::Value> {
        binding
            .validate_endpoint_activation(
                worker_id,
                artifact_generation,
                runtime_generation,
                now_monotonic_ms,
            )
            .ok()?;
        let registration = self.registrations.get(worker_id)?;
        let active = self.endpoints.get(worker_id)?;
        if active.binding_identity.as_ref() != Some(&binding.endpoint_identity())
            || active.pid != binding.process_identity().pid
            || active.generation != binding.generation()
        {
            return None;
        }
        let timeout_ms = u64::try_from(registration.io_timeout.as_millis())
            .ok()?
            .max(1);
        Some(serde_json::json!({
            "endpoint": registration.pipe_name,
            "expected_server_pid": std::process::id(),
            "expected_server_sid": registration.host_sid,
            "connect_timeout_ms": timeout_ms,
            "io_timeout_ms": timeout_ms,
            "worker_id": worker_id,
            "generation": binding.generation(),
            "runtime_generation": binding.runtime_generation(),
            "epoch": binding.epoch(),
            "session_id": binding.session_id(),
        }))
    }

    /// Disarm closes the pipe instance immediately but preserves the previous
    /// identity; the same epoch cannot be armed again.
    pub fn disarm(&mut self, worker_id: &str) -> bool {
        let removed = self.endpoints.remove(worker_id).is_some();
        if let Some(state) = self.arm_states.get_mut(worker_id) {
            state.disarm();
        }
        removed
    }

    /// Revoke only the exact armed endpoint identity.
    pub fn revoke(
        &mut self,
        worker_id: &str,
        identity: &EndpointBindingIdentity,
    ) -> io::Result<bool> {
        let state = self.arm_states.get_mut(worker_id).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Worker endpoint is not registered")
        })?;
        match state {
            EndpointArmState::Armed(current) if current == identity => {
                let removed = self.endpoints.remove(worker_id).is_some();
                state.revoke();
                Ok(removed)
            }
            EndpointArmState::Revoked(current) if current == identity => Ok(false),
            EndpointArmState::Disarmed {
                last_binding: Some(current),
            } if current == identity => {
                state.revoke();
                Ok(false)
            }
            _ => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "endpoint binding identity mismatch",
            )),
        }
    }

    fn reconcile_active(
        &mut self,
        worker_id: &str,
        binding: &TrustedWorkerIngressBinding,
        now_monotonic_ms: u64,
    ) -> io::Result<WorkerNamedPipeReconcileOutcome> {
        let registration = self.registrations.get(worker_id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Worker Named Pipe registration not found",
            )
        })?;
        let identity = binding.endpoint_identity();
        let pid = binding.process_identity().pid;
        let generation = binding.generation();
        if pid == 0 || generation == 0 || identity.epoch() == 0 {
            self.deactivate(worker_id);
            return Ok(WorkerNamedPipeReconcileOutcome::Inactive);
        }
        if let Some(current) = self.endpoints.get(worker_id) {
            if current.binding_identity.as_ref() == Some(&identity) {
                return Ok(WorkerNamedPipeReconcileOutcome::Unchanged);
            }
        }
        let was_active = self.endpoints.remove(worker_id).is_some();
        let state = self
            .arm_states
            .entry(worker_id.to_owned())
            .or_insert_with(EndpointArmState::disarmed);
        if was_active || matches!(state, EndpointArmState::Armed(current) if current != &identity) {
            state.revoke();
        }
        let previous_state = state.clone();
        let arm_result = match state {
            EndpointArmState::Disarmed { last_binding: None } => {
                state.arm(binding, now_monotonic_ms)
            }
            _ => state.rearm_for_new_session(binding, now_monotonic_ms),
        };
        arm_result.map_err(|error| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("endpoint arm rejected: {error:?}"),
            )
        })?;
        let endpoint = match WorkerNamedPipeEndpoint::bind(WorkerNamedPipeConfig {
            pipe_name: registration.pipe_name.clone(),
            host_sid: registration.host_sid.clone(),
            worker_sid: registration.worker_sid.clone(),
            worker_pid: pid,
            worker_id: worker_id.to_owned(),
            source_id: registration.source_id.clone(),
            station_generation: generation,
            io_timeout: registration.io_timeout,
        }) {
            Ok(endpoint) => Arc::new(endpoint),
            Err(error) => {
                *state = previous_state;
                return Err(error);
            }
        };
        self.endpoints.insert(
            worker_id.to_owned(),
            ActiveWorkerNamedPipeEndpoint {
                endpoint,
                pid,
                generation,
                binding_identity: Some(identity),
            },
        );
        Ok(if was_active {
            WorkerNamedPipeReconcileOutcome::Rebound
        } else {
            WorkerNamedPipeReconcileOutcome::Bound
        })
    }

    pub fn receive_and_enqueue(
        &mut self,
        worker_id: &str,
        hub: &mut WorkerIngressHub,
        runtime: &mut StationRuntime,
        now_monotonic_ms: u64,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
    ) -> io::Result<(u32, WorkerFrameHeader, SequenceAcceptance, usize)> {
        let binding = match runtime.active_worker_ingress_binding(worker_id, now_monotonic_ms) {
            Some(binding) => binding,
            None => {
                self.deactivate(worker_id);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime binding is not ACTIVE",
                ));
            }
        };
        let matches = self.endpoints.get(worker_id).is_some_and(|active| {
            binding.process_identity().pid == active.pid
                && binding.generation() == active.generation
                && active.binding_identity.as_ref() == Some(&binding.endpoint_identity())
        });
        if !matches {
            self.deactivate(worker_id);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station Runtime binding does not match the endpoint process",
            ));
        }
        let active = self
            .endpoints
            .get(worker_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "Worker is not READY"))?;
        active.endpoint.receive_and_enqueue_trusted(
            hub,
            runtime,
            &binding,
            now_monotonic_ms,
            receive_timestamp_ns,
            server_timestamp_ns,
        )
    }

    /// Receive one authenticated frame and forward it to the single
    /// Station Runtime owner. Endpoint manager owns only OS endpoint handles;
    /// mutable Runtime/ingress state never crosses this boundary.
    pub fn receive_and_forward(
        &mut self,
        worker_id: &str,
        client: &StationRuntimeControlClient,
        receive_timestamp_ns: u64,
        server_timestamp_ns: u64,
        owner_timeout: Duration,
    ) -> io::Result<(u32, WorkerFrameHeader, SequenceAcceptance, usize)> {
        if owner_timeout.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station Runtime owner timeout must be non-zero",
            ));
        }
        let binding = match client.active_ingress_binding(worker_id, owner_timeout) {
            Ok(Some(binding)) => binding,
            Ok(None) => {
                self.deactivate(worker_id);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station Runtime binding is not ACTIVE",
                ));
            }
            Err(error) => {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    format!("{error:?}"),
                ));
            }
        };
        let identity = binding.endpoint_identity();
        if self.active_endpoint_identity(worker_id) != Some(&identity) {
            self.deactivate(worker_id);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "endpoint session tuple changed",
            ));
        }
        let active = self
            .endpoints
            .get(worker_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "Worker is not ACTIVE"))?;
        active.endpoint.receive_and_forward(
            client,
            &identity,
            receive_timestamp_ns,
            server_timestamp_ns,
            owner_timeout,
        )
    }

    pub fn deactivate(&mut self, worker_id: &str) -> bool {
        let removed = self.endpoints.remove(worker_id).is_some();
        if let Some(state) = self.arm_states.get_mut(worker_id) {
            state.revoke();
        }
        removed
    }

    pub fn deactivate_all(&mut self) {
        self.endpoints.clear();
        for state in self.arm_states.values_mut() {
            state.revoke();
        }
    }

    pub fn endpoint_arm_state(&self, worker_id: &str) -> Option<&EndpointArmState> {
        self.arm_states.get(worker_id)
    }

    pub fn active_endpoint_identity(&self, worker_id: &str) -> Option<&EndpointBindingIdentity> {
        self.endpoints.get(worker_id)?.binding_identity.as_ref()
    }

    pub fn active_binding(&self, worker_id: &str) -> Option<(u32, u64)> {
        self.endpoints
            .get(worker_id)
            .map(|active| (active.pid, active.generation))
    }

    pub fn registered_worker_ids(&self) -> Vec<String> {
        self.registrations.keys().cloned().collect()
    }

    pub fn sequence_diagnostics(&self, worker_id: &str) -> io::Result<WorkerSequenceDiagnostics> {
        self.endpoints
            .get(worker_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "Worker is not READY"))?
            .endpoint
            .sequence_diagnostics()
    }
}

impl Default for WorkerNamedPipeEndpointManager {
    fn default() -> Self {
        Self::new()
    }
}

fn validate_config(config: &WorkerNamedPipeConfig) -> io::Result<()> {
    const PREFIX: &str = r"\\.\pipe\avic-worker-";
    let suffix = config.pipe_name.strip_prefix(PREFIX).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Worker pipe must use the local AVIC prefix",
        )
    })?;
    if suffix != config.worker_id
        || suffix.is_empty()
        || suffix.len() > 96
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
        || !config
            .worker_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        || config.worker_id.is_empty()
        || config.worker_id.len() >= 64
        || config.worker_pid == 0
        || config.station_generation == 0
        || config.source_id.trim().is_empty()
        || config.source_id.len() > 128
        || !valid_sid(&config.host_sid)
        || !valid_sid(&config.worker_sid)
        || config.io_timeout.is_zero()
        || config.io_timeout > Duration::from_secs(60)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Worker Named Pipe configuration",
        ));
    }
    Ok(())
}

fn valid_sid(value: &str) -> bool {
    value.starts_with("S-1-")
        && value.len() >= 7
        && value.len() <= 184
        && value.is_ascii()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn create_pipe(config: &WorkerNamedPipeConfig) -> io::Result<OwnedHandle> {
    let name: Vec<u16> = config.pipe_name.encode_utf16().chain(Some(0)).collect();
    let sddl = format!(
        "D:P(A;;GA;;;{})(A;;GA;;;{})",
        config.host_sid, config.worker_sid
    );
    let sddl: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut descriptor = ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            PIPE_BUFFER_BYTES,
            (WORKER_HEADER_SIZE as u32) + WORKER_MAX_PAYLOAD_BYTES as u32,
            0,
            &attributes,
        )
    };
    unsafe { LocalFree(descriptor as HLOCAL) };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateNamedPipeW returned a new owned kernel handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe as RawHandle) })
}

fn create_event() -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateEventW returned a new owned kernel handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
}

fn connect_pipe(pipe: HANDLE, deadline: Instant) -> io::Result<()> {
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    if unsafe { ConnectNamedPipe(pipe, &mut overlapped) } != 0 {
        return Ok(());
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_PIPE_CONNECTED {
        unsafe { SetEvent(event_handle) };
        return Ok(());
    }
    if error != ERROR_IO_PENDING {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    wait_overlapped(pipe, &mut overlapped, event_handle, deadline).map(|_| ())
}

fn wait_overlapped(
    pipe: HANDLE,
    overlapped: &mut OVERLAPPED,
    event: HANDLE,
    deadline: Instant,
) -> io::Result<u32> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        unsafe {
            CancelIoEx(pipe, overlapped);
            WaitForSingleObject(event, u32::MAX);
        }
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Worker pipe deadline exceeded",
        ));
    }
    let timeout = remaining
        .as_millis()
        .saturating_add(1)
        .min((u32::MAX - 1) as u128) as u32;
    let result = unsafe { WaitForSingleObject(event, timeout) };
    if result == WAIT_OBJECT_0 {
        let mut transferred = 0u32;
        if unsafe { GetOverlappedResult(pipe, overlapped, &mut transferred, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok(transferred);
    }
    if result == WAIT_TIMEOUT {
        unsafe {
            CancelIoEx(pipe, overlapped);
            WaitForSingleObject(event, u32::MAX);
        }
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Worker pipe deadline exceeded",
        ));
    }
    Err(io::Error::last_os_error())
}

fn read_pipe(pipe: HANDLE, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
    if buffer.is_empty() {
        return Ok(0);
    }
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    let mut transferred = 0u32;
    if unsafe {
        ReadFile(
            pipe,
            buffer.as_mut_ptr(),
            buffer.len().min(u32::MAX as usize) as u32,
            &mut transferred,
            &mut overlapped,
        )
    } != 0
    {
        return Ok(transferred as usize);
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_BROKEN_PIPE {
        return Ok(0);
    }
    if error != ERROR_IO_PENDING {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    wait_overlapped(pipe, &mut overlapped, event_handle, deadline).map(|n| n as usize)
}

fn write_pipe(pipe: HANDLE, buffer: &[u8], deadline: Instant) -> io::Result<usize> {
    if buffer.is_empty() {
        return Ok(0);
    }
    let event = create_event()?;
    let event_handle = event.as_raw_handle() as HANDLE;
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event_handle;
    let mut transferred = 0u32;
    if unsafe {
        WriteFile(
            pipe,
            buffer.as_ptr(),
            buffer.len().min(u32::MAX as usize) as u32,
            &mut transferred,
            &mut overlapped,
        )
    } != 0
    {
        return Ok(transferred as usize);
    }
    if unsafe { GetLastError() } != ERROR_IO_PENDING {
        return Err(io::Error::last_os_error());
    }
    wait_overlapped(pipe, &mut overlapped, event_handle, deadline).map(|n| n as usize)
}

struct PipeDeadlineIo {
    pipe: HANDLE,
    deadline: Instant,
}

impl Read for PipeDeadlineIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        read_pipe(self.pipe, buffer, self.deadline)
    }
}
impl Write for PipeDeadlineIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        write_pipe(self.pipe, buffer, self.deadline)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_delivery_reply(
    pipe: HANDLE,
    request: &WorkerFrameHeader,
    kind: WorkerFrameKind,
    error_code: u16,
    deadline: Instant,
) -> io::Result<()> {
    let payload = if kind == WorkerFrameKind::Nack {
        error_code.to_be_bytes().to_vec()
    } else {
        Vec::new()
    };
    let mut frame = vec![0u8; WORKER_HEADER_SIZE + payload.len()];
    frame[0..4].copy_from_slice(&crate::worker_contract::WORKER_FRAME_MAGIC.to_be_bytes());
    frame[4..6].copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MAJOR.to_be_bytes());
    frame[6..8].copy_from_slice(&crate::worker_contract::WORKER_PROTOCOL_MINOR.to_be_bytes());
    frame[8..10].copy_from_slice(&(WORKER_HEADER_SIZE as u16).to_be_bytes());
    frame[10..12].copy_from_slice(&(kind as u16).to_be_bytes());
    frame[16..20].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    frame[20..20 + request.worker_id.len()].copy_from_slice(request.worker_id.as_bytes());
    frame[84..92].copy_from_slice(&request.station_generation.to_be_bytes());
    frame[92..100].copy_from_slice(&request.sequence.to_be_bytes());
    frame[100..108].copy_from_slice(&request.correlation_id.to_be_bytes());
    frame[WORKER_HEADER_SIZE..].copy_from_slice(&payload);
    validate_worker_frame(&frame)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    let mut io = PipeDeadlineIo { pipe, deadline };
    io.write_all(&frame)
}

fn ingress_nack_code(error: &WorkerIngressError) -> u16 {
    match error {
        WorkerIngressError::LaneFull | WorkerIngressError::GlobalBudgetFull => 1,
        _ => 3,
    }
}

fn impersonated_client_sid(pipe: HANDLE) -> io::Result<String> {
    if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = token_user_sid_string(token);
        unsafe { CloseHandle(token) };
        result
    })();
    if unsafe { RevertToSelf() } == 0 {
        return Err(io::Error::last_os_error());
    }
    result
}

pub(crate) fn token_user_sid_string(token: HANDLE) -> io::Result<String> {
    let mut required = 0u32;
    unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut required) };
    if required == 0 || required > 64 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid TOKEN_USER size",
        ));
    }
    let words = (required as usize).div_ceil(std::mem::size_of::<usize>());
    let mut storage = vec![0usize; words];
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
    let mut sid_text = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut length = 0usize;
    unsafe {
        while *sid_text.add(length) != 0 {
            length += 1;
        }
    }
    let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(sid_text, length) })
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid SID UTF-16"));
    unsafe { LocalFree(sid_text as HLOCAL) };
    sid
}

pub(crate) fn current_process_sid() -> io::Result<String> {
    let mut token: HANDLE = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = token_user_sid_string(token);
    unsafe { CloseHandle(token) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_admission::{test_complete_evidence, DriverAdmissionGate, DriverProtocol};
    use crate::worker_ingress::{WorkerIngressLimits, WorkerLaneLimits};

    #[test]
    fn cached_bacnet_rpc_response_is_replayed_after_first_write_is_lost() {
        struct DropFirstResponse {
            writes: usize,
        }

        impl std::io::Write for DropFirstResponse {
            fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
                self.writes += 1;
                if self.writes == 1 {
                    Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "injected lost response",
                    ))
                } else {
                    Ok(0)
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let request = WorkerFrameHeader {
            kind: WorkerFrameKind::AppRequest2,
            flags: 0,
            payload_len: 0,
            worker_id: "bacnet-a".into(),
            station_generation: 7,
            sequence: 11,
            correlation_id: 13,
        };
        let response_payload = br#"{"rpc_id":"cov-1","action":"complete"}"#.to_vec();
        let mut cache = BTreeMap::new();
        let mut station_commits = 0usize;

        // Model the Station commit and cache publication that happen before
        // the endpoint attempts to write the response to the Worker.
        station_commits += 1;
        cache.insert(
            request.sequence,
            (
                request.correlation_id,
                WorkerFrameKind::AppResponse2,
                response_payload.clone(),
            ),
        );

        let mut lost = DropFirstResponse { writes: 0 };
        assert_eq!(
            write_cached_app_response(&cache, &request, WorkerFrameKind::AppResponse2, &mut lost,)
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );

        let mut retry_response = Vec::new();
        assert!(write_cached_app_response(
            &cache,
            &request,
            WorkerFrameKind::AppResponse2,
            &mut retry_response,
        )
        .unwrap());

        let parsed = validate_worker_frame(&retry_response).unwrap();
        assert_eq!(parsed.kind, WorkerFrameKind::AppResponse2);
        assert_eq!(parsed.worker_id, request.worker_id);
        assert_eq!(parsed.station_generation, request.station_generation);
        assert_eq!(parsed.sequence, request.sequence);
        assert_eq!(parsed.correlation_id, request.correlation_id);
        assert_eq!(&retry_response[WORKER_HEADER_SIZE..], response_payload);
        assert_eq!(
            station_commits, 1,
            "retry must not redispatch Station mutation"
        );
    }

    #[test]
    fn cached_bacnet_rpc_response_preserves_worker_correlation_and_kind() {
        let request = WorkerFrameHeader {
            kind: WorkerFrameKind::AppRequest1,
            flags: 0,
            payload_len: 0,
            worker_id: "bacnet-a".into(),
            station_generation: 7,
            sequence: 11,
            correlation_id: 13,
        };
        let payload = br#"{"schema_version":1}"#;

        for response_kind in [WorkerFrameKind::AppResponse1, WorkerFrameKind::AppResponse2] {
            let frame = build_cached_app_response(&request, response_kind, payload).unwrap();
            let parsed = validate_worker_frame(&frame).unwrap();
            assert_eq!(parsed.kind, response_kind);
            assert_eq!(parsed.worker_id, request.worker_id);
            assert_eq!(parsed.station_generation, request.station_generation);
            assert_eq!(parsed.sequence, request.sequence);
            assert_eq!(parsed.correlation_id, request.correlation_id);
            assert_eq!(&frame[WORKER_HEADER_SIZE..], payload);
        }
    }

    fn test_hub() -> WorkerIngressHub {
        WorkerIngressHub::new(WorkerIngressLimits {
            max_workers: 2,
            per_worker: WorkerLaneLimits {
                max_items: 4,
                max_bytes: 4096,
            },
            total_items: 8,
            total_bytes: 8192,
        })
        .unwrap()
    }

    #[test]
    fn endpoint_config_release_is_idempotent_and_preserves_fencing_state() {
        let sid = current_process_sid().unwrap();
        let mut manager = WorkerNamedPipeEndpointManager::new();
        manager
            .register_endpoint_config(
                "worker-a",
                WorkerNamedPipeRegistrationConfig {
                    source_id: "trusted:test-source".into(),
                    pipe_name: r"\\.\pipe\avic-worker-worker-a".into(),
                    host_sid: sid.clone(),
                    worker_sid: sid,
                    io_timeout: Duration::from_secs(2),
                },
            )
            .unwrap();
        assert!(manager.arm_states.contains_key("worker-a"));
        manager.unregister_endpoint_config("worker-a").unwrap();
        assert!(!manager.registrations.contains_key("worker-a"));
        assert!(manager.arm_states.contains_key("worker-a"));
        manager.unregister_endpoint_config("worker-a").unwrap();
    }

    #[test]
    fn manager_gates_endpoint_on_ready_and_rebinds_pid_generation() {
        let sid = current_process_sid().unwrap();
        let mut manager = WorkerNamedPipeEndpointManager::new();
        let mut hub = test_hub();
        let approval = DriverAdmissionGate::evaluate(
            "bacnet-a",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        manager
            .register_worker(
                &mut hub,
                approval,
                WorkerNamedPipeRegistrationConfig {
                    source_id: "trusted:bacnet-site-a".into(),
                    pipe_name: r"\\.\pipe\avic-worker-bacnet-a".into(),
                    host_sid: sid.clone(),
                    worker_sid: sid,
                    io_timeout: Duration::from_secs(2),
                },
                vec!["ahu.supply_temp".to_owned()],
            )
            .unwrap();
        let descriptor = manager
            .client_descriptor("bacnet-a", 1, Duration::from_secs(1))
            .unwrap();
        assert_eq!(descriptor["worker_id"], "bacnet-a");
        assert_eq!(descriptor["generation"], 1);
        assert_eq!(descriptor["expected_server_pid"], std::process::id());
        assert_eq!(
            descriptor["expected_server_sid"],
            current_process_sid().unwrap()
        );

        let stopped = WorkerRuntimeBinding {
            worker_id: "bacnet-a".into(),
            pid: None,
            generation: 1,
            lifecycle_state: WorkerLifecycleState::Stopped,
        };
        assert_eq!(
            manager.reconcile(&stopped).unwrap(),
            WorkerNamedPipeReconcileOutcome::Inactive
        );
        assert_eq!(manager.active_binding("bacnet-a"), None);

        let ready = WorkerRuntimeBinding {
            worker_id: "bacnet-a".into(),
            pid: Some(std::process::id()),
            generation: 1,
            lifecycle_state: WorkerLifecycleState::Ready,
        };
        assert_eq!(
            manager.reconcile(&ready).unwrap(),
            WorkerNamedPipeReconcileOutcome::Bound
        );
        assert_eq!(
            manager.active_binding("bacnet-a"),
            Some((std::process::id(), 1))
        );
        assert_eq!(
            manager.reconcile(&ready).unwrap(),
            WorkerNamedPipeReconcileOutcome::Unchanged
        );

        let next_generation = WorkerRuntimeBinding {
            generation: 2,
            ..ready.clone()
        };
        assert_eq!(
            manager.reconcile(&next_generation).unwrap(),
            WorkerNamedPipeReconcileOutcome::Rebound
        );
        assert_eq!(
            manager.active_binding("bacnet-a"),
            Some((std::process::id(), 2))
        );

        assert_eq!(
            manager.reconcile(&stopped).unwrap(),
            WorkerNamedPipeReconcileOutcome::Unbound
        );
        assert_eq!(manager.active_binding("bacnet-a"), None);
        manager.deactivate_all();
    }

    #[test]
    fn named_pipe_rejects_wrong_kernel_peer_pid() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::process::{Command, Stdio};

        let helper = std::env::var("AVIC_WORKER_NAMED_PIPE_E2E_CLIENT")
            .expect("Windows CI must build the C Named Pipe E2E helper");
        let sid = current_process_sid().unwrap();
        let worker_id = format!("bacnet-pid-fence-{}", std::process::id());
        let pipe_name = format!(r"\\.\pipe\avic-worker-{worker_id}");
        let mut child = Command::new(helper)
            .arg(&pipe_name)
            .arg(std::process::id().to_string())
            .arg(&sid)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the compiled C Named Pipe client");
        let child_pid = child.id();
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut ready = String::new();
        reader.read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "READY");

        let mut manager = WorkerNamedPipeEndpointManager::new();
        let mut hub = test_hub();
        let approval = DriverAdmissionGate::evaluate(
            worker_id.clone(),
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        manager
            .register_worker(
                &mut hub,
                approval,
                WorkerNamedPipeRegistrationConfig {
                    source_id: "trusted:bacnet-site-a".into(),
                    pipe_name: pipe_name.clone(),
                    host_sid: sid.clone(),
                    worker_sid: sid,
                    io_timeout: Duration::from_secs(3),
                },
                vec!["ahu.supply_temp".to_owned()],
            )
            .unwrap();

        manager
            .reconcile(&WorkerRuntimeBinding {
                worker_id: worker_id.clone(),
                pid: Some(child_pid.saturating_add(1)),
                generation: 1,
                lifecycle_state: WorkerLifecycleState::Ready,
            })
            .unwrap();

        writeln!(child.stdin.as_mut().unwrap(), "go").unwrap();
        drop(child.stdin.take());
        let result = manager
            .endpoints
            .get(&worker_id)
            .expect("test endpoint is bound")
            .endpoint
            .receive_and_enqueue(&mut hub, 100, 101);
        assert!(matches!(
            result,
            Err(ref error) if error.kind() == io::ErrorKind::PermissionDenied
        ));
        let mut output = String::new();
        reader.read_to_string(&mut output).unwrap();
        let _ = child.wait().unwrap();
        assert_ne!(output.trim(), "0 0", "foreign PID must never receive ACK");
        assert_eq!(hub.stats().queued_items, 0);
        manager.deactivate(&worker_id);
    }

    #[test]
    fn manager_rejects_pipe_name_not_bound_to_registered_worker() {
        let sid = current_process_sid().unwrap();
        let mut manager = WorkerNamedPipeEndpointManager::new();
        let mut hub = test_hub();
        let approval = DriverAdmissionGate::evaluate(
            "bacnet-a",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        let result = manager.register_worker(
            &mut hub,
            approval,
            WorkerNamedPipeRegistrationConfig {
                source_id: "trusted:bacnet-site-a".into(),
                pipe_name: r"\\.\pipe\avic-worker-other".into(),
                host_sid: sid.clone(),
                worker_sid: sid,
                io_timeout: Duration::from_secs(2),
            },
            vec!["ahu.supply_temp".to_owned()],
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(manager.registered_worker_ids().is_empty());
    }
    #[test]
    fn c_named_pipe_client_interoperates_with_rust_endpoint_end_to_end() {
        use crate::driver_admission::{
            test_complete_evidence, DriverAdmissionGate, DriverProtocol,
        };
        use crate::station_runtime::StationRuntime;
        use crate::worker_ingress::{WorkerIngressLimits, WorkerLaneLimits};
        use std::io::{BufRead, BufReader, Read, Write};
        use std::process::{Command, Stdio};

        let helper = std::env::var("AVIC_WORKER_NAMED_PIPE_E2E_CLIENT")
            .expect("Windows CI must build the C Named Pipe E2E helper");
        let sid = current_process_sid().unwrap();
        let pipe_name = r"\\.\pipe\avic-worker-bacnet-a";
        let mut child = Command::new(helper)
            .arg(pipe_name)
            .arg(std::process::id().to_string())
            .arg(&sid)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the compiled C Worker Named Pipe client");
        let child_pid = child.id();
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut ready = String::new();
        reader.read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "READY");

        let mut manager = WorkerNamedPipeEndpointManager::new();
        let mut hub = WorkerIngressHub::new(WorkerIngressLimits {
            max_workers: 2,
            per_worker: WorkerLaneLimits {
                max_items: 4,
                max_bytes: 4096,
            },
            total_items: 8,
            total_bytes: 8192,
        })
        .unwrap();
        let approval = DriverAdmissionGate::evaluate(
            "bacnet-a",
            DriverProtocol::BacnetIp,
            test_complete_evidence(),
        )
        .unwrap();
        manager
            .register_worker(
                &mut hub,
                approval,
                WorkerNamedPipeRegistrationConfig {
                    source_id: "trusted:bacnet-site-a".into(),
                    pipe_name: pipe_name.into(),
                    host_sid: sid.clone(),
                    worker_sid: sid,
                    io_timeout: Duration::from_secs(3),
                },
                vec!["ahu.supply_temp".to_owned()],
            )
            .unwrap();
        manager
            .reconcile(&WorkerRuntimeBinding {
                worker_id: "bacnet-a".into(),
                pid: Some(child_pid),
                generation: 1,
                lifecycle_state: WorkerLifecycleState::Ready,
            })
            .unwrap();

        writeln!(child.stdin.as_mut().unwrap(), "go").unwrap();
        drop(child.stdin.take());
        let (actual_pid, header, acceptance, count) = manager
            .endpoints
            .get("bacnet-a")
            .expect("READY endpoint")
            .endpoint
            .receive_and_enqueue(&mut hub, 100, 101)
            .unwrap();
        let mut client_output = String::new();
        reader.read_to_string(&mut client_output).unwrap();
        let exit = child.wait().unwrap();
        assert!(exit.success(), "C client failed: {client_output}");
        assert_eq!(client_output.trim(), "0 0");
        assert_eq!(actual_pid, child_pid);
        assert_eq!(header.worker_id, "bacnet-a");
        assert_eq!(header.correlation_id, 77);
        assert!(!acceptance.duplicate);
        assert_eq!(count, 1);
        assert_eq!(hub.stats().queued_items, 1);

        let mut runtime = StationRuntime::new("site-a", 1).unwrap();
        runtime.start().unwrap();
        assert!(matches!(
            hub.publish_next(&mut runtime, 100),
            crate::worker_ingress::WorkerPublishOutcome::Quarantined {
                worker_id,
                error: crate::station_runtime::PointPublishError::SessionNotAdmitted,
            } if worker_id == "bacnet-a"
        ));
        assert!(runtime.point_snapshot("ahu.supply_temp").is_none());
        assert_eq!(hub.stats().quarantined_items, 1);
        manager.deactivate("bacnet-a");
    }
}
