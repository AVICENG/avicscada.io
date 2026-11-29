"""Event-driven Point Runtime adapter for the AVIC MQTT Paho C Worker.

The native worker owns MQTT networking and emits bounded AVIC IPC events. This
adapter owns topic-to-point routing, payload validation and Point Runtime writes.
"""
from __future__ import annotations

from datetime import datetime, timezone
import json
from math import isfinite
import threading
import time
from typing import Any

from avic_core.drivers.binding_contracts import MqttPointBinding
from avic_core.drivers.mqtt_topics import mqtt_topic_matches
from avic_core.drivers.native_worker import NativeDriverWorker


class MqttCWorkerPointAdapter:
    """Read-only MQTT event consumer; no MQTT publish/control API is exposed."""

    MAX_PAYLOAD_BYTES = 262_144
    MAX_RESTART_ATTEMPTS = 6
    CIRCUIT_BREAKER_COOLDOWN_SECONDS = 300.0

    def __init__(
        self, *, worker_command, core, driver_instance_id: str,
        config: dict[str, Any], bindings: list[MqttPointBinding],
        installation_id: str, project_id: str, station_id: str,
        generation: int = 1, timeout_seconds: float = 8.0,
    ) -> None:
        from avic_core.domain.models import PointQuality

        if not bindings:
            raise ValueError("MQTT C Worker requires at least one point binding")
        if len({item.point_id for item in bindings}) != len(bindings):
            raise ValueError("duplicate MQTT point_id binding")
        self.core = core
        self.point_runtime = core.point_runtime
        self.driver_instance_id = driver_instance_id
        self.bindings = tuple(bindings)
        self._by_topic: dict[str, list[MqttPointBinding]] = {}
        for binding in self.bindings:
            self._by_topic.setdefault(binding.topic, []).append(binding)
        self._PointQuality = PointQuality
        self._worker_config = {
            "protocol": "mqtt",
            "host": str(config["host"]),
            "port": int(config.get("port", 8883 if config.get("tls_ca_certs") else 1883)),
            "keepalive": int(config.get("keepalive", 60)),
            "client_id": str(config.get("client_id") or f"avic-{driver_instance_id[:12]}"),
            "mqtt_version": str(config.get("protocol", "3.1.1")),
            "tls_ca_file": str(config["tls_ca_certs"]) if config.get("tls_ca_certs") else None,
            "bindings": [
                {
                    "point_id": item.point_id, "topic": item.topic, "qos": item.qos,
                    "payload_format": item.payload_format, "value_path": item.value_path,
                    "scale": item.scale, "offset": item.offset,
                }
                for item in self.bindings
            ],
        }
        self._worker_command = tuple(worker_command)
        self._installation_id = installation_id
        self._project_id = project_id
        self._station_id = station_id
        self._worker_generation = int(generation)
        self._worker_timeout = float(timeout_seconds)
        self._worker = self._create_worker()
        self._orphaned_workers: list[NativeDriverWorker] = []
        self._reader_failure_seen = False
        self._circuit_open_until = 0.0
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._lock = threading.RLock()
        self._started = False
        self._connected = False
        self._success_count = 0
        self._failure_count = 0
        self._unknown_topic_count = 0
        self._last_errors: dict[str, str] = {}
        self._last_message_at: dict[str, str] = {}
        self._restart_count = 0
        self._restart_attempts = 0
        self._next_restart_at = 0.0
        self._last_restart_error: str | None = None
        self._last_restart_at: float | None = None

    def _create_worker(self) -> NativeDriverWorker:
        return NativeDriverWorker(
            self._worker_command, installation_id=self._installation_id,
            project_id=self._project_id, station_id=self._station_id,
            driver_instance_id=self.driver_instance_id, generation=self._worker_generation,
            timeout_seconds=self._worker_timeout,
        )

    @staticmethod
    def _worker_process_alive(worker: Any) -> bool:
        """Fail closed unless diagnostics positively confirm process termination."""
        diagnostics = getattr(worker, "diagnostics", None)
        if not callable(diagnostics):
            return True
        try:
            state = diagnostics()
        except Exception:
            return True
        return not isinstance(state, dict) or bool(state.get("process_alive", True))

    def _schedule_restart(self, detail: str) -> None:
        now = time.monotonic()
        # Preserve the first actionable failure reason during an active backoff.
        # Repeated health polls must not overwrite a more specific orphan/reap
        # failure with the generic "process exited" observation.
        if self._next_restart_at > now:
            return
        self._last_restart_error = detail[:1024]
        self._connected = False
        self._mark_all(self._PointQuality.BAD_COMMUNICATION, self._last_restart_error)
        if self._restart_attempts >= self.MAX_RESTART_ATTEMPTS:
            self._circuit_open_until = now + self.CIRCUIT_BREAKER_COOLDOWN_SECONDS
            self._next_restart_at = self._circuit_open_until
            self._last_restart_error = (
                f"MQTT Worker circuit breaker open for {self.CIRCUIT_BREAKER_COOLDOWN_SECONDS:.0f}s: "
                f"{detail}"
            )[:1024]
            return
        delay = min(60.0, float(2 ** min(self._restart_attempts, 6)))
        self._restart_attempts += 1
        self._next_restart_at = now + delay

    def _restart_worker_if_due(self) -> bool:
        now = time.monotonic()
        if self._stop.is_set() or now < self._next_restart_at:
            return False
        self._orphaned_workers = [
            worker for worker in self._orphaned_workers if self._worker_process_alive(worker)
        ]
        if self._orphaned_workers:
            self._schedule_restart("orphan MQTT Worker process may still be alive; restart withheld")
            return False
        previous = self._worker
        try:
            previous.close()
        except Exception as exc:
            if self._worker_process_alive(previous):
                self._schedule_restart(
                    f"previous Worker could not be reaped; restart withheld: {type(exc).__name__}: {exc}"
                )
                return False
        if self._worker_process_alive(previous):
            self._schedule_restart("previous Worker process remains alive; restart withheld")
            return False
        self._worker_generation += 1
        candidate = self._create_worker()
        try:
            candidate.start(self._worker_config)
        except Exception as exc:
            close_error = None
            try:
                candidate.close()
            except Exception as close_exc:
                close_error = close_exc
            if self._worker_process_alive(candidate):
                detail = f"; close failed: {type(close_error).__name__}: {close_error}" if close_error else ""
                failure = (
                    "Worker restart failed and candidate termination is unconfirmed; restart withheld: "
                    f"{type(exc).__name__}: {exc}{detail}"
                )
                # Publish the actionable failure before exposing the orphan in
                # diagnostics; readers must never observe orphan_count > 0 with
                # only the earlier generic process-exit reason.
                self._last_restart_error = failure[:1024]
                self._orphaned_workers.append(candidate)
                self._schedule_restart(failure)
                return False
            self._schedule_restart(f"Worker restart failed: {type(exc).__name__}: {exc}")
            return False
        self._worker = candidate
        self._reader_failure_seen = False
        self._restart_count += 1
        self._restart_attempts = 0
        self._next_restart_at = 0.0
        self._circuit_open_until = 0.0
        self._last_restart_error = None
        self._last_restart_at = time.monotonic()
        self._connected = False
        return True
    def start(self) -> None:
        with self._lock:
            if self._started:
                return
            try:
                self._worker.start(self._worker_config)
            except Exception:
                try:
                    self._worker.close()
                except Exception:
                    pass
                if self._worker_process_alive(self._worker):
                    self._orphaned_workers.append(self._worker)
                raise
            self._stop.clear()
            self._thread = threading.Thread(
                target=self._consume_events, name=f"avic-mqtt-c-{self.driver_instance_id[:8]}",
                daemon=True,
            )
            self._thread.start()
            self._started = True

    @staticmethod
    def _parse_timestamp(value: Any) -> datetime:
        if not isinstance(value, str) or not value.endswith("Z"):
            raise ValueError("MQTT event timestamp must be UTC RFC3339")
        parsed = datetime.fromisoformat(value[:-1] + "+00:00")
        if parsed.utcoffset() != timezone.utc.utcoffset(parsed):
            raise ValueError("MQTT event timestamp must be UTC")
        return parsed

    @staticmethod
    def _extract(payload: bytes, binding: MqttPointBinding) -> Any:
        if len(payload) > MqttCWorkerPointAdapter.MAX_PAYLOAD_BYTES:
            raise ValueError("MQTT payload exceeds 256 KiB safety limit")
        if binding.payload_format == "raw":
            value: Any = payload.decode("utf-8")
        else:
            value = json.loads(payload.decode("utf-8"))
            for part in binding.value_path.split("."):
                if isinstance(value, dict) and part in value:
                    value = value[part]
                elif isinstance(value, list) and part.isdigit() and int(part) < len(value):
                    value = value[int(part)]
                else:
                    raise ValueError(f"JSON value_path not found: {binding.value_path}")
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            value = float(value) * float(binding.scale) + float(binding.offset)
            if not isfinite(value):
                raise ValueError("decoded/scaled MQTT value is not finite")
        elif binding.scale != 1.0 or binding.offset != 0.0:
            raise ValueError("scale/offset can only be applied to numeric MQTT values")
        return value

    def _mark_all(self, quality, reason: str) -> None:
        for binding in self.bindings:
            try:
                self.point_runtime.mark_quality(
                    binding.point_id, quality, source_driver_id=self.driver_instance_id,
                )
            except Exception as exc:
                self._last_errors[binding.point_id] = (
                    f"{reason}; quality update failed: {type(exc).__name__}: {exc}"
                )

    def _consume_sample(self, payload: dict[str, Any]) -> None:
        topic = payload.get("topic")
        bindings = [item for item in self.bindings
                    if isinstance(topic, str) and mqtt_topic_matches(item.topic, topic)]
        if not bindings:
            self._unknown_topic_count += 1
            return
        body = payload.get("payload")
        if not isinstance(body, str):
            raise ValueError("MQTT IPC sample payload must be UTF-8 text")
        raw = body.encode("utf-8")
        if len(raw) > self.MAX_PAYLOAD_BYTES:
            raise ValueError("MQTT payload exceeds 256 KiB safety limit")
        timestamp = self._parse_timestamp(payload.get("received_at"))
        qos = payload.get("qos")
        if isinstance(qos, bool) or qos not in (0, 1, 2):
            raise ValueError("MQTT IPC sample has invalid QoS")
        for binding in bindings:
            try:
                value = self._extract(raw, binding)
                sample = self.point_runtime.publish(
                    binding.point_id, value, quality=self._PointQuality.GOOD,
                    timestamp=timestamp, source_driver_id=self.driver_instance_id,
                )
                self._last_errors.pop(binding.point_id, None)
                self._last_message_at[binding.point_id] = (
                    sample.timestamp.isoformat() if sample.timestamp else timestamp.isoformat()
                )
                self._success_count += 1
            except Exception as exc:
                error = f"{type(exc).__name__}: {exc}"
                self._last_errors[binding.point_id] = error
                self._failure_count += 1
                try:
                    self.point_runtime.mark_quality(
                        binding.point_id, self._PointQuality.BAD_CONFIGURATION,
                        source_driver_id=self.driver_instance_id,
                    )
                except Exception:
                    pass

    def _consume_events(self) -> None:
        next_health_check = time.monotonic() + 10.0
        while not self._stop.is_set():
            try:
                diagnostics = self._worker.diagnostics()
            except Exception as exc:
                diagnostics = {}
                self._reader_failure_seen = True
                self._schedule_restart(f"Worker diagnostics failed: {type(exc).__name__}: {exc}")
            if (not diagnostics.get("process_alive", False)
                    or not diagnostics.get("started", True)
                    or diagnostics.get("reader_failed", False)
                    or self._reader_failure_seen):
                # Do not push the retry deadline forward on every failed poll.
                # Once the deadline expires, attempt recovery before scheduling
                # another backoff interval.
                if self._next_restart_at and time.monotonic() >= self._next_restart_at:
                    self._restart_worker_if_due()
                    next_health_check = time.monotonic() + 10.0
                    continue
                self._schedule_restart(diagnostics.get("failure_reason") or "MQTT Worker process exited or was fenced")
                if self._stop.wait(min(0.25, max(0.0, self._next_restart_at - time.monotonic()))):
                    break
                self._restart_worker_if_due()
                next_health_check = time.monotonic() + 10.0
                continue
            try:
                event = self._worker.next_event(timeout_seconds=0.25)
            except Exception as exc:
                self._reader_failure_seen = True
                self._schedule_restart(f"{type(exc).__name__}: {exc}")
                continue
            if event is None:
                if time.monotonic() >= next_health_check:
                    try:
                        status = self._worker.health_check()
                        if status.get("state") != "RUNNING":
                            raise RuntimeError(f"MQTT Worker health state is {status.get('state')!r}")
                    except Exception as exc:
                        # A negative status response may leave the OS process alive
                        # even though its protocol runtime is no longer RUNNING.
                        # Gracefully close it before scheduling a new generation.
                        try:
                            self._worker.close()
                        except Exception:
                            pass
                        self._reader_failure_seen = True
                        self._schedule_restart(f"health probe failed: {type(exc).__name__}: {exc}")
                        continue
                    next_health_check = time.monotonic() + 10.0
                continue
            try:
                if event.kind == "status":
                    connected = event.payload.get("connected")
                    if isinstance(connected, bool):
                        self._connected = connected
                        if not connected:
                            self._mark_all(self._PointQuality.BAD_COMMUNICATION, "MQTT broker disconnected")
                    continue
                if event.kind == "fault":
                    detail = str(event.payload.get("message") or "MQTT C Worker fault")
                    topic = event.payload.get("topic")
                    if isinstance(topic, str):
                        affected = [item for item in self.bindings if mqtt_topic_matches(item.topic, topic)]
                        for binding in affected:
                            self._last_errors[binding.point_id] = detail[:512]
                            self._failure_count += 1
                            try:
                                self.point_runtime.mark_quality(
                                    binding.point_id, self._PointQuality.BAD_CONFIGURATION,
                                    source_driver_id=self.driver_instance_id,
                                )
                            except Exception as exc:
                                self._last_errors[binding.point_id] = (
                                    f"{detail}; quality update failed: {type(exc).__name__}: {exc}"
                                )[:512]
                        continue
                    self._last_errors["__worker__"] = detail[:512]
                    self._connected = False
                    self._failure_count += 1
                    self._mark_all(self._PointQuality.BAD_COMMUNICATION, detail)
                    continue
                if event.kind != "sample":
                    continue
                self._consume_sample(event.payload)
            except Exception as exc:
                self._failure_count += 1
                self._last_errors["__event__"] = f"{type(exc).__name__}: {exc}"

    def stop(self) -> None:
        with self._lock:
            if not self._started and not self._orphaned_workers:
                return
            self._stop.set()
            thread = self._thread
        if thread is not None and thread is not threading.current_thread():
            join_timeout = min(310.0, self._worker_timeout + 6.0)
            thread.join(timeout=join_timeout)
            if thread.is_alive():
                raise TimeoutError("MQTT C Worker event consumer did not stop within its bounded shutdown window")
        errors = []
        workers = [self._worker, *self._orphaned_workers]
        for worker in workers:
            try:
                worker.close()
            except Exception as exc:
                errors.append(exc)
            if self._worker_process_alive(worker):
                errors.append(RuntimeError("MQTT C Worker process termination could not be confirmed"))
        self._orphaned_workers = [
            worker for worker in self._orphaned_workers if self._worker_process_alive(worker)
        ]
        if errors:
            raise RuntimeError(
                "MQTT C Worker shutdown failed: " + "; ".join(
                    f"{type(exc).__name__}: {exc}" for exc in errors
                )
            )
        self._mark_all(self._PointQuality.STALE, "MQTT driver stopped")
        with self._lock:
            self._thread = None
            self._started = False
            self._connected = False
    def close(self) -> None:
        self.stop()

    def diagnostics(self) -> dict:
        return {
            "driver_id": "mqtt", "mode": "C_PAHO_READ_ONLY_EVENT_WORKER",
            "write_supported": False, "connected": self._connected,
            "started": self._started, "broker": f"{self._worker_config['host']}:{self._worker_config['port']}",
            "configured_points": len(self.bindings), "subscribed_topics": len(self._by_topic),
            "success_count": self._success_count, "failure_count": self._failure_count,
            "unknown_topic_count": self._unknown_topic_count,
            "last_message_at": dict(self._last_message_at),
            "last_errors": dict(self._last_errors),
            "recovery": {
                "restart_count": self._restart_count,
                "restart_attempts": self._restart_attempts,
                "worker_generation": self._worker_generation,
                "last_restart_error": self._last_restart_error,
                "circuit_open": time.monotonic() < self._circuit_open_until,
                "circuit_open_for_seconds": max(0.0, self._circuit_open_until - time.monotonic()),
                "orphaned_worker_count": len(self._orphaned_workers),
                "reader_failure_seen": self._reader_failure_seen,
                "next_retry_in_seconds": max(0.0, self._next_restart_at - time.monotonic()),
            },
            "worker": self._worker.diagnostics(),
        }
