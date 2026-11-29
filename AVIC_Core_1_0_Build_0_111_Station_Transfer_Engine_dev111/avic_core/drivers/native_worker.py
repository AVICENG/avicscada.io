"""Protocol-agnostic subprocess supervisor for native AVIC driver workers.

The NativeDriverWorker is a protocol-agnostic subprocess supervisor. This
module supervises process lifecycle and IPC identity only; it does not implement
BACnet, Modbus, MQTT, OPC UA, S7, or any other wire protocol. Callers validate
protocol results against DriverInstance/bindings and publish through Point Runtime.
"""
from __future__ import annotations

from collections import deque
from datetime import datetime, timezone
from pathlib import Path
import queue
import os
import subprocess
import threading
import time
from typing import Any, Sequence
from uuid import uuid4

from avic_core.drivers.ipc import (
    DriverEnvelope, DriverIpcError, SequenceGuard, read_frame, write_frame,
)


class NativeWorkerError(RuntimeError):
    pass


class NativeDriverWorker:
    """One isolated worker process, one DriverInstance, one generation."""

    EVENT_QUEUE_CAPACITY = 256
    ASYNC_EVENT_KINDS = frozenset({
        "event", "sample", "device_discovered", "point_discovered",
        "fault", "diagnostics", "status",
    })
    REPLACEABLE_EVENT_CLASSES = frozenset({"sample", "telemetry"})

    def __init__(
        self,
        command: Sequence[str],
        *,
        installation_id: str,
        project_id: str,
        station_id: str,
        driver_instance_id: str,
        generation: int,
        timeout_seconds: float = 5.0,
    ) -> None:
        if not command:
            raise ValueError("worker command is required")
        executable = Path(command[0])
        if not executable.is_absolute() or not executable.is_file():
            raise ValueError("Native worker executable must be an existing absolute file path")
        if not all(isinstance(v, str) and v.strip() for v in (
            installation_id, project_id, station_id, driver_instance_id,
        )):
            raise ValueError("complete DriverInstance scope is required")
        if isinstance(generation, bool) or not isinstance(generation, int) or generation <= 0:
            raise ValueError("worker generation must be positive")
        if not 0.1 <= float(timeout_seconds) <= 300:
            raise ValueError("worker timeout must be between 0.1 and 300 seconds")

        self.command = tuple(str(v) for v in command)
        self.installation_id = installation_id
        self.project_id = project_id
        self.station_id = station_id
        self.driver_instance_id = driver_instance_id
        self.worker_id = str(uuid4())
        self.generation = generation
        self.timeout_seconds = float(timeout_seconds)
        self._process: subprocess.Popen[bytes] | None = None
        self._responses: queue.Queue[tuple[bool, Any]] = queue.Queue(maxsize=128)
        self._events: queue.Queue[DriverEnvelope] = queue.Queue(maxsize=self.EVENT_QUEUE_CAPACITY)
        self._event_overflow_count = 0
        self._event_received_count = 0
        self._request_sequence = 0
        # The stdout reader is the sole owner of this guard. It validates one
        # monotonic sequence across BOTH asynchronous events and command replies.
        self._inbound_guard = SequenceGuard()
        self._inbound_sequence_gaps = 0
        self._lock = threading.RLock()
        # Serializes lifecycle transitions with reads; IPC stdout remains independently monitored.
        self._lifecycle_lock = threading.RLock()
        self._exchange_lock = threading.RLock()
        self._reader: threading.Thread | None = None
        self._stderr_reader: threading.Thread | None = None
        self._stderr_tail: deque[str] = deque(maxlen=100)
        self._started = False
        self._reader_failed = False
        self._closing = False
        self._failure_reason: str | None = None
        self._termination_action: str | None = None
        self._worker_version: str | None = None

    def start(self, config: dict[str, Any]) -> None:
        with self._lifecycle_lock:
            with self._lock:
                if self._process is not None:
                    raise NativeWorkerError("worker process has already been created")
                if not isinstance(config, dict):
                    raise TypeError("worker config must be an object")
                inherited = os.environ
                safe_env = {
                    key: inherited[key] for key in (
                        "PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL",
                    ) if key in inherited
                }
                self._process = subprocess.Popen(
                    self.command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE, bufsize=0, shell=False, env=safe_env,
                    close_fds=True,
                )
                self._reader = threading.Thread(target=self._read_stdout, name="avic-native-worker-stdout", daemon=True)
                self._stderr_reader = threading.Thread(target=self._read_stderr, name="avic-native-worker-stderr", daemon=True)
                self._reader.start()
                self._stderr_reader.start()
            try:
                initialized = self._request("initialize", {})
                if initialized.kind != "initialized" or initialized.payload.get("protocol") != "avic.driver.ipc" or initialized.payload.get("version") != 1:
                    raise NativeWorkerError("Native worker handshake protocol/version mismatch")
                with self._lock:
                    self._worker_version = str(initialized.payload.get("worker_version") or "unknown")
                configured = self._request("configure", config)
                if configured.kind != "configured":
                    raise NativeWorkerError("Native worker did not confirm configuration")
                started = self._request("start", {})
                if started.kind != "status" or started.payload.get("state") != "RUNNING":
                    raise NativeWorkerError("Native worker did not enter RUNNING state")
                with self._lock:
                    if self._reader_failed or self._process is None or self._process.poll() is not None:
                        raise NativeWorkerError("Native worker IPC/process failed during startup")
                    self._started = True
            except Exception:
                self._terminate()
                raise

    def _validate_inbound_identity(self, frame: DriverEnvelope) -> None:
        if (
            frame.installation_id != self.installation_id
            or frame.project_id != self.project_id
            or frame.station_id != self.station_id
            or frame.driver_instance_id != self.driver_instance_id
            or frame.worker_id != self.worker_id
            or frame.generation != self.generation
        ):
            raise NativeWorkerError("Native worker inbound identity/generation mismatch")
        try:
            if self._inbound_guard.accept(frame.generation, frame.sequence):
                with self._lock:
                    self._inbound_sequence_gaps += 1
        except DriverIpcError as exc:
            raise NativeWorkerError(f"Native worker inbound sequence rejected: {exc}") from exc

    def _reader_failure(self, detail: str) -> None:
        # Any reader failure invalidates the IPC session, even when no command
        # is currently waiting for a response. Keep lifecycle state fail-closed.
        with self._lock:
            self._reader_failed = True
            self._started = False
            # Preserve the initiating fault (for example request timeout);
            # EOF caused by our own terminate must not overwrite its diagnosis.
            if self._failure_reason is None:
                self._failure_reason = str(detail)[:1024]
        # There is at most one outstanding request because exchanges are
        # serialized. Never let a full response queue block the stdout reader.
        try:
            self._responses.put_nowait((False, detail))
        except queue.Full:
            pass

    def _read_stdout(self) -> None:
        process = self._process
        if process is None or process.stdout is None:
            return
        try:
            while True:
                frame = read_frame(process.stdout)
                if frame is None:
                    # Fence unexpected EOF immediately. EOF after an intentional
                    # shutdown is normal only if the child actually exits.
                    with self._lock:
                        expected_shutdown = self._closing
                        if expected_shutdown:
                            self._started = False
                    if not expected_shutdown:
                        self._reader_failure("worker stdout closed unexpectedly (EOF)")
                    try:
                        process.wait(timeout=0.5)
                    except subprocess.TimeoutExpired:
                        self._reader_failure("worker stdout closed while process remained alive; terminating")
                        reaped = self._terminate_child(process)
                        with self._lock:
                            self._termination_action = "eof_terminated" if reaped else "eof_kill_timeout"
                            if not reaped:
                                self._failure_reason = (
                                    (self._failure_reason or "unexpected stdout EOF")
                                    + "; process remains alive after kill escalation"
                                )[:1024]
                    stderr_reader = self._stderr_reader
                    if stderr_reader is not None and stderr_reader is not threading.current_thread():
                        stderr_reader.join(timeout=0.5)
                    return

                if not isinstance(frame, DriverEnvelope):
                    raise NativeWorkerError("worker returned an invalid IPC frame")
                self._validate_inbound_identity(frame)

                if frame.kind in self.ASYNC_EVENT_KINDS and frame.correlation_id is not None and frame.kind != "status":
                    raise NativeWorkerError("asynchronous IPC event must not have a correlation_id")
                if frame.kind in self.ASYNC_EVENT_KINDS and frame.correlation_id is None:
                    with self._lock:
                        self._event_received_count += 1
                    try:
                        self._events.put_nowait(frame)
                    except queue.Full:
                        with self._lock:
                            self._event_overflow_count += 1
                        event_class = frame.payload.get("event_class")
                        replaceable_sample = (
                            event_class in self.REPLACEABLE_EVENT_CLASSES
                            and frame.kind in {"event", "sample"}
                        ) or (
                            frame.kind == "sample" and event_class is None
                        )
                        if not replaceable_sample:
                            raise NativeWorkerError(
                                "critical asynchronous event queue overflow; worker fenced"
                            )
                        # Drop-newest is allowed only for explicitly typed sample
                        # telemetry. Critical discovery/fault/lifecycle events fail closed.
                    continue

                if frame.correlation_id is None:
                    raise NativeWorkerError(
                        f"non-event worker message {frame.kind!r} has no correlation_id"
                    )
                try:
                    self._responses.put_nowait((True, frame))
                except queue.Full:
                    raise NativeWorkerError("worker response queue overflow")
        except Exception as exc:
            self._reader_failure(f"{type(exc).__name__}: {exc}")
            # A malformed or unrouteable stream is a protocol fault. Fence the
            # process immediately; do not keep accepting frames after the fault.
            if process.poll() is None:
                reaped = self._terminate_child(process)
                with self._lock:
                    self._termination_action = "reader_failure_terminated" if reaped else "reader_failure_kill_timeout"
                    if not reaped:
                        self._failure_reason = ((self._failure_reason or "worker reader failure") + "; process remains alive after kill escalation")[:1024]

    @staticmethod
    def _terminate_child(process: subprocess.Popen[bytes]) -> bool:
        """Bounded terminate/kill escalation; return whether the child was reaped."""
        if process.poll() is not None:
            return True
        try:
            process.terminate()
        except OSError:
            pass
        try:
            process.wait(timeout=2)
            return True
        except subprocess.TimeoutExpired:
            pass
        try:
            process.kill()
        except OSError:
            pass
        try:
            process.wait(timeout=2)
            return True
        except subprocess.TimeoutExpired:
            return process.poll() is not None

    def _read_stderr(self) -> None:
        process = self._process
        if process is None or process.stderr is None:
            return
        for raw in iter(process.stderr.readline, b""):
            # The worker must never log credentials; retain only a bounded tail
            # for operational diagnostics if it exits unexpectedly.
            with self._lock:
                self._stderr_tail.append(raw.decode("utf-8", errors="replace").rstrip())

    def _envelope(self, kind: str, payload: dict[str, Any]) -> DriverEnvelope:
        self._request_sequence += 1
        return DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=str(uuid4()), kind=kind,
            installation_id=self.installation_id, project_id=self.project_id,
            station_id=self.station_id, driver_instance_id=self.driver_instance_id,
            worker_id=self.worker_id, generation=self.generation,
            sequence=self._request_sequence,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload=payload,
        )

    def _request(self, kind: str, payload: dict[str, Any]) -> DriverEnvelope:
        with self._exchange_lock:
            return self._request_serialized(kind, payload)

    def _request_serialized(self, kind: str, payload: dict[str, Any]) -> DriverEnvelope:
        with self._lock:
            process = self._process
            if process is None or process.poll() is not None:
                raise NativeWorkerError(f"Native worker is not alive; stderr={list(self._stderr_tail)[-10:]}")
            if process.stdin is None:
                raise NativeWorkerError("Native worker stdin is unavailable")
            request = self._envelope(kind, payload)
            stdin = process.stdin

        # A child can stop reading stdin while remaining alive. A direct pipe
        # write would then block forever before the response timeout even starts.
        # Isolate the write and apply one end-to-end monotonic deadline to both
        # sending and receiving the request.
        deadline = time.monotonic() + self.timeout_seconds
        write_result: queue.Queue[Exception | None] = queue.Queue(maxsize=1)

        def write_request() -> None:
            try:
                write_frame(stdin, request)
            except Exception as exc:
                write_result.put(exc)
            else:
                write_result.put(None)

        writer = threading.Thread(
            target=write_request, name="avic-native-worker-stdin", daemon=True
        )
        writer.start()
        try:
            write_error = write_result.get(timeout=max(0.0, deadline - time.monotonic()))
        except queue.Empty as exc:
            with self._lock:
                self._reader_failed = True
                self._started = False
                self._failure_reason = f"request write timeout: {kind}"
            self._terminate()
            writer.join(timeout=1)
            raise NativeWorkerError(f"Native worker timed out writing IPC request for {kind}") from exc

        if write_error is not None:
            if isinstance(write_error, DriverIpcError):
                raise NativeWorkerError(f"invalid outbound IPC request: {write_error}") from write_error
            with self._lock:
                self._reader_failed = True
                self._started = False
                self._failure_reason = f"IPC write failed: {type(write_error).__name__}: {write_error}"[:1024]
            self._terminate()
            raise NativeWorkerError(f"failed to send IPC request: {write_error}") from write_error

        try:
            ok, response = self._responses.get(timeout=max(0.0, deadline - time.monotonic()))
        except queue.Empty as exc:
            with self._lock:
                self._reader_failed = True
                self._started = False
                self._failure_reason = f"request timeout: {kind}"
            self._terminate()
            raise NativeWorkerError(f"Native worker timed out handling {kind}") from exc
        if not ok:
            self._terminate()
            raise NativeWorkerError(f"Native worker IPC closed: {response}; stderr={list(self._stderr_tail)[-10:]}")
        if not isinstance(response, DriverEnvelope):
            raise NativeWorkerError("Native worker returned an invalid IPC frame")
        if response.correlation_id != request.message_id:
            self._terminate()
            raise NativeWorkerError("Native worker response correlation mismatch")
        if response.kind == "error":
            raise NativeWorkerError(str(response.payload.get("message") or response.payload.get("code") or "worker error"))
        return response

    def health_check(self) -> dict[str, Any]:
        """Probe Worker status through bounded IPC; callers own restart policy."""
        response = self._request("get_status", {})
        if response.kind != "status":
            raise NativeWorkerError(f"worker health probe returned {response.kind!r}, expected 'status'")
        return dict(response.payload)

    def drain_events(self, max_items: int = EVENT_QUEUE_CAPACITY) -> list[DriverEnvelope]:
        """Return queued asynchronous events without blocking the IPC reader."""
        if isinstance(max_items, bool) or not isinstance(max_items, int) or not 1 <= max_items <= self.EVENT_QUEUE_CAPACITY:
            raise ValueError(f"max_items must be between 1 and {self.EVENT_QUEUE_CAPACITY}")
        events = []
        for _ in range(max_items):
            try:
                events.append(self._events.get_nowait())
            except queue.Empty:
                break
        return events

    def next_event(self, timeout_seconds: float = 0.0) -> DriverEnvelope | None:
        """Wait briefly for one asynchronous worker event; return None on timeout."""
        if isinstance(timeout_seconds, bool) or not isinstance(timeout_seconds, (int, float)):
            raise ValueError("timeout_seconds must be a number between 0 and 30")
        timeout = float(timeout_seconds)
        if not 0.0 <= timeout <= 30.0:
            raise ValueError("timeout_seconds must be between 0 and 30")
        try:
            return self._events.get(timeout=timeout)
        except queue.Empty:
            return None

    def read(self, request: dict[str, Any]) -> dict[str, Any]:
        with self._lifecycle_lock:
            with self._lock:
                if not self._started or self._reader_failed or self._closing:
                    raise NativeWorkerError("Native worker is not started or IPC session has failed")
            if not isinstance(request, dict):
                raise TypeError("read request must be an object")
            response = self._request("read", request)
            if response.kind == "read_error":
                raise NativeWorkerError(str(response.payload.get("message", "protocol read failed")))
            if response.kind != "read_result":
                raise NativeWorkerError(f"unexpected worker response: {response.kind}")
            return response.payload

    def discover_devices(self, request: dict[str, Any]) -> dict[str, Any]:
        """Run a bounded read-only device discovery command in the native Worker."""
        with self._lifecycle_lock:
            with self._lock:
                if not self._started or self._reader_failed or self._closing:
                    raise NativeWorkerError("Native worker is not started or IPC session has failed")
            if not isinstance(request, dict):
                raise TypeError("discovery request must be an object")
            timeout_ms = request.get("timeout_ms")
            if timeout_ms is not None and (
                isinstance(timeout_ms, bool) or not isinstance(timeout_ms, int)
                or timeout_ms < 100
                or timeout_ms > max(100, int((self.timeout_seconds - 0.5) * 1000))
            ):
                raise ValueError("discovery timeout exceeds the Native Worker IPC deadline")
            response = self._request("discover", request)
            if response.kind == "discovery_error":
                raise NativeWorkerError(str(response.payload.get("message", "device discovery failed")))
            if response.kind != "device_discovery_result":
                raise NativeWorkerError(f"unexpected worker discovery response: {response.kind}")
            return response.payload

    def diagnostics(self) -> dict[str, Any]:
        with self._lock:
            process = self._process
            return {
                "worker_id": self.worker_id,
                "worker_version": self._worker_version,
                "generation": self.generation,
                # Kept for compatibility; gaps now cover the complete inbound stream.
                "response_sequence_gaps": self._inbound_sequence_gaps,
                "inbound_sequence_gaps": self._inbound_sequence_gaps,
                "event_queue_depth": self._events.qsize(),
                "event_received_count": self._event_received_count,
                "event_overflow_count": self._event_overflow_count,
                "started": self._started,
                "reader_failed": self._reader_failed,
                "closing": self._closing,
                "failure_reason": self._failure_reason,
                "termination_action": self._termination_action,
                "process_alive": process is not None and process.poll() is None,
                "exit_code": process.poll() if process is not None else None,
                "stderr_tail": list(self._stderr_tail)[-10:],
            }

    def _terminate(self) -> None:
        with self._lock:
            process = self._process
            self._started = False
            self._closing = True
        if process is None:
            return
        action = "already_exited"
        if process.poll() is None:
            action = "terminate"
            try:
                process.terminate()
            except OSError:
                pass
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                action = "kill"
                try:
                    process.kill()
                except OSError:
                    pass
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired as exc:
                    action = "kill_timeout"
                    with self._lock:
                        self._termination_action = action
                        self._failure_reason = ((self._failure_reason or "worker termination failed") + "; process could not be reaped after kill")[:1024]
                    raise NativeWorkerError("Native worker did not exit after terminate/kill escalation") from exc
        with self._lock:
            self._termination_action = action
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass
        reader = self._reader
        if reader is not None and reader is not threading.current_thread():
            reader.join(timeout=1)
        stderr_reader = self._stderr_reader
        if stderr_reader is not None and stderr_reader is not threading.current_thread():
            stderr_reader.join(timeout=1)

    def close(self) -> None:
        with self._lifecycle_lock:
            process = self._process
            if process is None:
                return
            with self._lock:
                self._closing = True
            if process.poll() is None:
                try:
                    self._request("stop", {})
                    self._request("shutdown", {})
                    process.wait(timeout=2)
                except Exception:
                    self._terminate()
            with self._lock:
                self._started = False
            for stream in (process.stdin, process.stdout, process.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass
            reader = self._reader
            if reader is not None and reader is not threading.current_thread():
                reader.join(timeout=1)
            stderr_reader = self._stderr_reader
            if stderr_reader is not None and stderr_reader is not threading.current_thread():
                stderr_reader.join(timeout=1)

    def __enter__(self) -> "NativeDriverWorker":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()
