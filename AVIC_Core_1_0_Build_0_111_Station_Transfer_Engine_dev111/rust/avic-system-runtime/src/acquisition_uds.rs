//! Linux AVAQ acquisition endpoint, separate from telemetry-only AVWK UDS.
//!
//! The Supervisor/Host adapter supplies a ProcessIdentity pinned at launch and
//! the expected effective UID/GID. The endpoint verifies the process start token
//! around SO_PEERCRED inspection before issuing an authenticated channel binding.
//! This module does not own Worker lifecycle, scheduling, or Point publication.

use crate::acquisition_binding::{AcquisitionSessionIdentity, AuthenticatedAcquisitionBinding};
use crate::acquisition_channel::{
    AcquisitionChannelError, AcquisitionChannelEvent, AcquisitionChannelSession,
};
use crate::acquisition_contract::AcquisitionReadRequest;
use crate::acquisition_runtime_owner::AcquisitionDispatchRequest;
use crate::acquisition_runtime_queue::{
    AcquisitionRuntimeIngress, AcquisitionRuntimePublishError,
};
use crate::acquisition_frame::{ACQUISITION_FRAME_HEADER_SIZE, ACQUISITION_FRAME_MAX_PAYLOAD};
use crate::control_sync::ProcessIdentity;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcquisitionPeerCredentials {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Debug)]
pub enum AcquisitionUdsError {
    Io(String),
    InvalidPath,
    UnsafeDirectory,
    SocketAlreadyExists,
    InvalidTimeout,
    AcceptTimeout,
    PeerCredentialsUnavailable,
    PeerIdentityMismatch,
    ProcessIdentityChanged,
    InvalidFrameLength,
    Channel(AcquisitionChannelError),
    RuntimeQueue(AcquisitionRuntimePublishError),
}

impl From<io::Error> for AcquisitionUdsError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

pub struct AcquisitionUdsEndpoint {
    path: PathBuf,
    listener: UnixListener,
    process_identity: ProcessIdentity,
    expected_uid: u32,
    expected_gid: u32,
    session_identity: AcquisitionSessionIdentity,
    io_timeout: Duration,
}

impl AcquisitionUdsEndpoint {
    /// Bind one private AVAQ endpoint for one Supervisor-pinned Worker process.
    pub fn bind(
        path: impl AsRef<Path>,
        process_identity: ProcessIdentity,
        expected_uid: u32,
        expected_gid: u32,
        session_identity: AcquisitionSessionIdentity,
        io_timeout: Duration,
    ) -> Result<Self, AcquisitionUdsError> {
        if io_timeout.is_zero() || io_timeout > Duration::from_secs(60) {
            return Err(AcquisitionUdsError::InvalidTimeout);
        }
        if process_identity.pid == 0
            || process_identity.start_token == 0
            || session_identity.generation == 0
            || session_identity.worker_epoch == 0
        {
            return Err(AcquisitionUdsError::PeerIdentityMismatch);
        }
        let path = path.as_ref().to_path_buf();
        use std::os::unix::ffi::OsStrExt;
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 100 {
            return Err(AcquisitionUdsError::InvalidPath);
        }
        let parent = path.parent().ok_or(AcquisitionUdsError::InvalidPath)?;
        let metadata = fs::symlink_metadata(parent)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            return Err(AcquisitionUdsError::UnsafeDirectory);
        }
        if fs::symlink_metadata(&path).is_ok() {
            return Err(AcquisitionUdsError::SocketAlreadyExists);
        }
        if !crate::process_host::verify_process_identity(&process_identity)
            .map_err(|_| AcquisitionUdsError::ProcessIdentityChanged)?
        {
            return Err(AcquisitionUdsError::ProcessIdentityChanged);
        }
        let listener = UnixListener::bind(&path)?;
        if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
            drop(listener);
            let _ = fs::remove_file(&path);
            return Err(AcquisitionUdsError::Io(error.to_string()));
        }
        listener.set_nonblocking(true)?;
        Ok(Self {
            path,
            listener,
            process_identity,
            expected_uid,
            expected_gid,
            session_identity,
            io_timeout,
        })
    }

    /// Accept a persistent Worker connection and authenticate its kernel peer.
    pub fn accept_authenticated(&self) -> Result<AcquisitionUdsConnection, AcquisitionUdsError> {
        let deadline = Instant::now() + self.io_timeout;
        let (stream, _) = loop {
            match self.listener.accept() {
                Ok(pair) => break pair,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(AcquisitionUdsError::AcceptTimeout);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        };
        stream.set_read_timeout(Some(self.io_timeout))?;
        stream.set_write_timeout(Some(self.io_timeout))?;
        if !crate::process_host::verify_process_identity(&self.process_identity)
            .map_err(|_| AcquisitionUdsError::ProcessIdentityChanged)?
        {
            return Err(AcquisitionUdsError::ProcessIdentityChanged);
        }
        let peer = peer_credentials(&stream)?;
        if peer.pid != self.process_identity.pid
            || peer.uid != self.expected_uid
            || peer.gid != self.expected_gid
        {
            return Err(AcquisitionUdsError::PeerIdentityMismatch);
        }
        if !crate::process_host::verify_process_identity(&self.process_identity)
            .map_err(|_| AcquisitionUdsError::ProcessIdentityChanged)?
        {
            return Err(AcquisitionUdsError::ProcessIdentityChanged);
        }
        let binding = AuthenticatedAcquisitionBinding::after_peer_authentication(
            self.session_identity.clone(),
        )
        .map_err(|error| AcquisitionUdsError::Channel(AcquisitionChannelError::Binding(error)))?;
        Ok(AcquisitionUdsConnection {
            stream,
            channel: AcquisitionChannelSession::new(binding.clone()),
            binding,
            io_timeout: self.io_timeout,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for AcquisitionUdsEndpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub struct AcquisitionUdsConnection {
    stream: UnixStream,
    channel: AcquisitionChannelSession,
    binding: AuthenticatedAcquisitionBinding,
    io_timeout: Duration,
}

impl AcquisitionUdsConnection {
    /// Return the exact session binding created only after kernel peer authentication.
    /// The Station Runtime owner pins this identity to its active control binding.
    pub fn authenticated_binding(&self) -> &AuthenticatedAcquisitionBinding {
        &self.binding
    }

    /// Send a typed dispatch emitted by this Station's Runtime owner.
    /// Worker/task/sequence/correlation are cross-checked before AVAQ framing.
    pub(crate) fn send_runtime_dispatch(
        &mut self,
        dispatch: AcquisitionDispatchRequest,
    ) -> Result<(), AcquisitionUdsError> {
        let identity = self.binding.identity();
        if dispatch.worker_id != identity.worker_id
            || dispatch.request.station_id != identity.station_id
            || dispatch.request.artifact_id != identity.artifact_id
            || dispatch.request.generation != identity.generation
            || dispatch.request.worker_id != identity.worker_id
            || dispatch.request.driver_instance_id != identity.driver_instance_id
            || dispatch.request.worker_epoch != identity.worker_epoch
            || dispatch.request.worker_session_id != identity.worker_session_id
            || dispatch.task_id != dispatch.request.task_id
            || dispatch.dispatch_sequence != dispatch.request.dispatch_sequence
            || dispatch.correlation_id != dispatch.request.correlation_id
        {
            return Err(AcquisitionUdsError::PeerIdentityMismatch);
        }
        self.send_read_request(dispatch.request)
    }

    /// Send one bounded read request; the channel enforces single-flight semantics.
    pub fn send_read_request(
        &mut self,
        request: AcquisitionReadRequest,
    ) -> Result<(), AcquisitionUdsError> {
        self.stream.set_write_timeout(Some(self.io_timeout))?;
        let frame = self
            .channel
            .begin_request(request)
            .map_err(AcquisitionUdsError::Channel)?;
        self.stream.write_all(&frame)?;
        Ok(())
    }

    /// Execute one owner-issued dispatch on this dedicated Worker transport
    /// task. Intermediate receipt/protocol events are forwarded; the call
    /// returns only after ReadResult or NACK completes the channel request.
    pub(crate) fn serve_runtime_dispatch(
        &mut self,
        dispatch: AcquisitionDispatchRequest,
        ingress: &AcquisitionRuntimeIngress,
    ) -> Result<(), AcquisitionUdsError> {
        self.send_runtime_dispatch(dispatch)?;
        loop {
            let Some(event) = self.receive_event()? else {
                continue;
            };
            let terminal = matches!(
                &event,
                AcquisitionChannelEvent::ReadResult(_)
                    | AcquisitionChannelEvent::DispatchRejected(_)
            );
            ingress
                .try_publish(&self.binding, event)
                .map_err(AcquisitionUdsError::RuntimeQueue)?;
            if terminal {
                return Ok(());
            }
        }
    }

    /// Read one validated event and enqueue it through the bounded Station
    /// Runtime ingress using this connection's authenticated session identity.
    /// Queue saturation is returned with the original event for explicit retry
    /// or session-fault handling by the transport task.
    pub fn receive_and_publish(
        &mut self,
        ingress: &AcquisitionRuntimeIngress,
    ) -> Result<bool, AcquisitionUdsError> {
        let Some(event) = self.receive_event()? else {
            return Ok(false);
        };
        ingress
            .try_publish(&self.binding, event)
            .map_err(AcquisitionUdsError::RuntimeQueue)?;
        Ok(true)
    }

    /// Read and validate one Worker AVAQ event under a fixed I/O deadline.
    pub fn receive_event(
        &mut self,
    ) -> Result<Option<AcquisitionChannelEvent>, AcquisitionUdsError> {
        self.stream.set_read_timeout(Some(self.io_timeout))?;
        let mut header = [0u8; ACQUISITION_FRAME_HEADER_SIZE];
        self.stream.read_exact(&mut header)?;
        let payload_len =
            u32::from_be_bytes(header[20..24].try_into().expect("fixed AVAQ header")) as usize;
        if payload_len > ACQUISITION_FRAME_MAX_PAYLOAD {
            return Err(AcquisitionUdsError::InvalidFrameLength);
        }
        let mut frame = Vec::with_capacity(ACQUISITION_FRAME_HEADER_SIZE + payload_len);
        frame.extend_from_slice(&header);
        frame.resize(ACQUISITION_FRAME_HEADER_SIZE + payload_len, 0);
        self.stream
            .read_exact(&mut frame[ACQUISITION_FRAME_HEADER_SIZE..])?;
        let (_, event) = self
            .channel
            .accept_worker_frame(&frame)
            .map_err(AcquisitionUdsError::Channel)?;
        Ok(event)
    }
}

fn peer_credentials(
    stream: &UnixStream,
) -> Result<AcquisitionPeerCredentials, AcquisitionUdsError> {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
        return Err(AcquisitionUdsError::PeerCredentialsUnavailable);
    }
    let credentials = unsafe { credentials.assume_init() };
    Ok(AcquisitionPeerCredentials {
        pid: credentials.pid as u32,
        uid: credentials.uid,
        gid: credentials.gid,
    })
}
