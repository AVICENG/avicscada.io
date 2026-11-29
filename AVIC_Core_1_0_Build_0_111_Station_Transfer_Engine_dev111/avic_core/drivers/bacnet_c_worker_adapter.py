"""BACnet/IP C Worker adapter publishing bound values into Point Runtime.

One isolated C Worker is created per unique IPv4 endpoint + Device Instance.
The adapter owns binding validation, typed conversion and quality publication;
the C Worker owns BACnet transport and application-tag decoding.
"""
from __future__ import annotations

from math import isfinite
import socket
import time
from typing import Any, Callable

from avic_core.drivers.native_worker import NativeDriverWorker
from avic_core.network.identity import DeviceIdentityResolver


class BacnetCWorkerConfigurationError(ValueError):
    """A binding cannot be represented by the first BACnet C Worker contract."""


class BacnetCWorkerPointAdapter:
    """Read-only BACnet C Worker adapter with Status_Flags quality and alarm mapping."""

    def __init__(
        self, *, worker_command, core, driver_instance_id: str,
        bindings: list[dict[str, Any]], installation_id: str, project_id: str,
        station_id: str, generation: int = 1, timeout_seconds: float = 3.0,
        worker_factory: Callable[..., Any] = NativeDriverWorker,
        identity_resolver: DeviceIdentityResolver | None = None,
    ) -> None:
        from avic_core.domain.models import PointQuality

        if not bindings:
            raise ValueError("BACnet C Worker requires at least one point binding")
        if not 0.1 <= float(timeout_seconds) <= 30.0:
            raise ValueError("BACnet C Worker timeout must be between 0.1 and 30 seconds")
        if not worker_command:
            raise ValueError("BACnet C Worker executable is required")
        self.core = core
        self.point_runtime = core.point_runtime
        self.driver_instance_id = driver_instance_id
        self.worker_command = tuple(worker_command)
        self.installation_id = installation_id
        self.project_id = project_id
        self.station_id = station_id
        self.generation = int(generation)
        self.timeout_seconds = float(timeout_seconds)
        self.timeout_ms = max(100, min(30000, int(self.timeout_seconds * 1000)))
        self._PointQuality = PointQuality
        self._worker_factory = worker_factory
        self.identity_resolver = identity_resolver or DeviceIdentityResolver()
        self.bindings = tuple(dict(item) for item in bindings)
        self._workers: dict[tuple[str, int, int], Any] = {}
        # Processes whose termination could not be proven remain fenced here.
        self._orphaned_workers: list[Any] = []
        self._worker_configs: dict[tuple[str, int, int], dict[str, Any]] = {}
        self._worker_generations: dict[tuple[str, int, int], int] = {}
        self._restart_attempts: dict[tuple[str, int, int], int] = {}
        self._restart_not_before: dict[tuple[str, int, int], float] = {}
        self._last_errors: dict[str, str] = {}
        self._status_flag_errors: dict[str, str] = {}
        self._alarm_errors: dict[str, str] = {}
        self._success_count = 0
        self._failure_count = 0
        self._closed = False

        point_ids = [str(item.get("point_id", "")) for item in self.bindings]
        if any(not value.strip() for value in point_ids) or len(set(point_ids)) != len(point_ids):
            raise BacnetCWorkerConfigurationError("BACnet bindings require unique non-empty point_id values")

        groups: dict[tuple[str, int, int], dict[str, Any]] = {}
        for binding in self.bindings:
            address = binding.get("address")
            if not isinstance(address, (tuple, list)) or len(address) != 2:
                raise BacnetCWorkerConfigurationError("BACnet binding address must be [IPv4, UDP port]")
            host, port = str(address[0]), int(address[1])
            device = int(binding["device_instance"])
            object_type = int(binding["object_type"])
            object_instance = int(binding["object_instance"])
            property_id = int(binding.get("property_id", 85))
            array_index = binding.get("array_index")
            if array_index is not None:
                raise BacnetCWorkerConfigurationError(
                    "BACnet C Worker v1 does not support array_index"
                )
            if not 0 <= device <= 4_194_303:
                raise BacnetCWorkerConfigurationError("Invalid BACnet Device Instance")
            if not 0 <= object_type < 1024 or not 0 <= object_instance <= 4_194_303:
                raise BacnetCWorkerConfigurationError("Invalid BACnet object identifier")
            if not 0 <= property_id < 0x3FFFFF:
                raise BacnetCWorkerConfigurationError("Invalid BACnet property identifier")
            if not 1 <= port <= 65535:
                raise BacnetCWorkerConfigurationError("Invalid BACnet UDP port")
            import ipaddress
            try:
                host = str(ipaddress.IPv4Address(host))
            except ipaddress.AddressValueError as exc:
                raise BacnetCWorkerConfigurationError("BACnet C Worker v1 requires an IPv4 address") from exc
            scale, offset = float(binding.get("scale", 1.0)), float(binding.get("offset", 0.0))
            if not isfinite(scale) or not isfinite(offset):
                raise BacnetCWorkerConfigurationError("BACnet scale and offset must be finite")
            key = (host, port, device)
            groups.setdefault(key, {
                "host": host, "port": port, "device_instance": device,
            })

        try:
            for key, config in groups.items():
                with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as port_socket:
                    port_socket.bind(("0.0.0.0", 0))
                    local_port = int(port_socket.getsockname()[1])
                self._worker_configs[key] = {
                    "protocol": "bacnet-ip", **config,
                    "local_port": local_port, "timeout_ms": self.timeout_ms,
                }
                self._worker_generations[key] = self.generation
                self._restart_attempts[key] = 0
                self._workers[key] = self._spawn_worker(key, self.generation)
        except Exception:
            self.close()
            raise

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

    def _spawn_worker(self, key: tuple[str, int, int], generation: int):
        worker = self._worker_factory(
            self.worker_command,
            installation_id=self.installation_id,
            project_id=self.project_id,
            station_id=self.station_id,
            driver_instance_id=self.driver_instance_id,
            generation=generation,
            timeout_seconds=max(8.0, self.timeout_seconds * 2.0 + 2.0),
        )
        try:
            worker.start(dict(self._worker_configs[key]))
        except Exception as start_error:
            close_error = None
            try:
                worker.close()
            except Exception as exc:
                close_error = exc
            if self._worker_process_alive(worker):
                # Retain a handle so shutdown can retry. Never let a failed
                # startup silently orphan a process that may still own a socket.
                self._orphaned_workers.append(worker)
                detail = f"; close failed: {type(close_error).__name__}: {close_error}" if close_error else ""
                raise RuntimeError(
                    "BACnet C Worker startup failed and process termination "
                    f"could not be confirmed; restart withheld{detail}"
                ) from start_error
            raise
        return worker

    def _recover_worker(self, key: tuple[str, int, int]):
        attempts = self._restart_attempts.get(key, 0)
        if attempts >= 3:
            raise RuntimeError("BACnet C Worker restart limit reached (3 attempts)")
        delay = min(0.25 * (2 ** attempts), 1.0)
        not_before = self._restart_not_before.get(key, 0.0)
        if time.monotonic() < not_before:
            raise RuntimeError("BACnet C Worker restart backoff is active")
        if delay:
            time.sleep(delay)
        previous = self._workers.get(key)
        if previous is not None:
            close_error = None
            try:
                previous.close()
            except Exception as exc:
                close_error = exc
            if self._worker_process_alive(previous):
                detail = f": {type(close_error).__name__}: {close_error}" if close_error else ""
                raise RuntimeError(
                    "BACnet C Worker previous process is still alive; "
                    f"restart withheld{detail}"
                )
        generation = self._worker_generations[key] + 1
        # Advance generation and consume the attempt before spawn: even a
        # failed spawn is fenced and cannot create an unbounded rapid retry loop.
        self._worker_generations[key] = generation
        self._restart_attempts[key] = attempts + 1
        self._restart_not_before[key] = time.monotonic() + delay
        worker = self._spawn_worker(key, generation)
        self._workers[key] = worker
        return worker

    def _read_with_recovery(self, key: tuple[str, int, int], request: dict[str, Any]):
        worker = self._workers[key]
        try:
            return worker.read(request)
        except Exception:
            diagnostics = worker.diagnostics() if callable(getattr(worker, "diagnostics", None)) else {}
            # A BACnet protocol Error/Abort/Reject or device timeout is not a
            # process failure. Restart only when the IPC process is fenced/dead.
            if diagnostics.get("process_alive", True) and not diagnostics.get("reader_failed", False):
                raise
            replacement = self._recover_worker(key)
            result = replacement.read(request)  # exactly one retry; reads only
            self._restart_attempts[key] = 0
            self._restart_not_before.pop(key, None)
            return result

    @staticmethod
    def _decode_typed_value(payload: dict[str, Any]) -> Any:
        if not isinstance(payload, dict):
            raise ValueError("BACnet C Worker returned no typed_value object")
        kind = payload.get("value_type")
        value = payload.get("value")
        if kind == "null":
            if value is not None:
                raise ValueError("BACnet Null value must be JSON null")
            return None
        if kind == "boolean":
            if not isinstance(value, bool):
                raise ValueError("BACnet Boolean value has invalid JSON type")
            return value
        if kind in {"unsigned", "signed", "enumerated"}:
            if isinstance(value, bool) or not isinstance(value, (int, str)):
                raise ValueError(f"BACnet {kind} value has invalid JSON type")
            if isinstance(value, str):
                if kind != "unsigned" or not value.isdecimal():
                    raise ValueError("Only large BACnet Unsigned values may use decimal strings")
                value = int(value, 10)
            if kind == "unsigned" and value < 0:
                raise ValueError("BACnet Unsigned value cannot be negative")
            if kind == "enumerated" and value < 0:
                raise ValueError("BACnet Enumerated value cannot be negative")
            return value
        if kind in {"real", "double"}:
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise ValueError(f"BACnet {kind} value has invalid JSON type")
            result = float(value)
            if not isfinite(result):
                raise ValueError("BACnet floating-point value is not finite")
            return result
        if kind == "character_string":
            if not isinstance(value, str):
                raise ValueError("BACnet CharacterString value has invalid JSON type")
            return value
        if kind == "octet_string":
            if not isinstance(value, str) or len(value) % 2 or any(
                char not in "0123456789abcdefABCDEF" for char in value
            ):
                raise ValueError("BACnet OctetString must be an even-length HEX string")
            return value.lower()
        if kind == "bit_string":
            if not isinstance(value, list) or any(not isinstance(bit, bool) for bit in value):
                raise ValueError("BACnet BitString must be a Boolean array")
            if len(value) > 256:
                raise ValueError("BACnet BitString exceeds 256 bits")
            return list(value)
        raise ValueError(f"Unsupported or unknown BACnet typed value: {kind!r}")

    @staticmethod
    def _apply_scale(value: Any, binding: dict[str, Any]) -> Any:
        scale = float(binding.get("scale", 1.0))
        offset = float(binding.get("offset", 0.0))
        if isinstance(value, bool):
            if scale != 1.0 or offset != 0.0:
                raise BacnetCWorkerConfigurationError("Scale/offset is not valid for Boolean BACnet values")
            return value
        if isinstance(value, (int, float)):
            result = float(value) * scale + offset
            if not isfinite(result):
                raise ValueError("Scaled BACnet value is not finite")
            return result
        if scale != 1.0 or offset != 0.0:
            raise BacnetCWorkerConfigurationError("Scale/offset requires a numeric BACnet value")
        return value

    def _read_status_flags(self, worker, key, binding) -> list[bool] | None:
        if int(binding.get("property_id", 85)) == 111:
            return None
        try:
            response = self._read_with_recovery(key, {
                "host": key[0], "device_instance": key[2],
                "object_type": int(binding["object_type"]),
                "object_instance": int(binding["object_instance"]),
                "property_id": 111,
                "timeout_ms": self.timeout_ms,
            })
            flags = self._decode_typed_value(response.get("typed_value"))
            if not isinstance(flags, list) or len(flags) != 4 or any(
                not isinstance(flag, bool) for flag in flags
            ):
                return None
            self._status_flag_errors.pop(str(binding["point_id"]), None)
            return flags
        except Exception as exc:
            self._status_flag_errors[str(binding["point_id"])] = (
                f"{type(exc).__name__}: {exc}"
            )[:512]
            return None

    @staticmethod
    def _quality_from_status_flags(flags: list[bool] | None):
        from avic_core.domain.models import PointQuality
        if flags is None:
            return PointQuality.UNCERTAIN
        if flags[3]:  # out_of_service
            return PointQuality.DISABLED
        if flags[1]:  # fault
            return PointQuality.BAD_COMMUNICATION
        if flags[2]:  # overridden
            return PointQuality.UNCERTAIN
        return PointQuality.GOOD

    def _forward_in_alarm(self, binding: dict[str, Any], flags: list[bool]) -> str | None:
        alarm_service = getattr(self.core, "alarms", None)
        if alarm_service is None:
            return "AlarmService is unavailable"
        point_id = str(binding["point_id"])
        alarm_key = "bacnet.in_alarm"
        metadata = {
            "protocol": "bacnet-ip",
            "device_instance": int(binding["device_instance"]),
            "object_type": int(binding["object_type"]),
            "object_instance": int(binding["object_instance"]),
            "property_id": int(binding.get("property_id", 85)),
            "status_flags": [bool(flag) for flag in flags],
        }
        try:
            if flags[0]:
                alarm_service.raise_alarm(
                    station_id=self.station_id, source_id=point_id,
                    alarm_key=alarm_key, name=f"BACnet in_alarm: {point_id}",
                    message="BACnet Status_Flags reports in_alarm",
                    category="EQUIPMENT", priority=3, metadata=metadata,
                )
            else:
                try:
                    alarm = alarm_service.get_alarm_by_key(
                        self.station_id, point_id, alarm_key
                    )
                except KeyError:
                    return None
                alarm_service.return_to_normal(
                    alarm.alarm_id,
                    message="BACnet Status_Flags in_alarm cleared",
                    details=metadata,
                )
            return None
        except Exception as exc:
            return f"{type(exc).__name__}: {exc}"[:512]

    def discover(self, *, timeout_ms: int | None = None, max_results: int = 128,
                 low_limit: int | None = None, high_limit: int | None = None) -> dict:
        """Discover BACnet/IP devices using a bounded Who-Is/I-Am exchange in C."""
        if self._closed:
            raise RuntimeError("BACnet C Worker adapter is closed")
        duration = self.timeout_ms if timeout_ms is None else timeout_ms
        if isinstance(duration, bool) or not isinstance(duration, int) or not 100 <= duration <= self.timeout_ms:
            raise BacnetCWorkerConfigurationError(
                f"Discovery timeout_ms must be between 100 and configured worker timeout ({self.timeout_ms})"
            )
        if isinstance(max_results, bool) or not isinstance(max_results, int) or not 1 <= max_results <= 512:
            raise BacnetCWorkerConfigurationError("Discovery max_results must be between 1 and 512")
        if (low_limit is None) != (high_limit is None):
            raise BacnetCWorkerConfigurationError("BACnet discovery requires both low_limit and high_limit")
        request = {"timeout_ms": duration, "max_results": max_results}
        if low_limit is not None:
            if (isinstance(low_limit, bool) or not isinstance(low_limit, int)
                    or isinstance(high_limit, bool) or not isinstance(high_limit, int)
                    or not 0 <= low_limit <= high_limit <= 4_194_303):
                raise BacnetCWorkerConfigurationError("Invalid BACnet Device Instance discovery range")
            request.update({"low_limit": low_limit, "high_limit": high_limit})
        worker = next(iter(self._workers.values()), None)
        if worker is None:
            raise RuntimeError("BACnet C Worker adapter has no active worker")
        result = worker.discover(request)
        if not isinstance(result, dict):
            raise RuntimeError("BACnet C Worker discovery returned a non-object response")
        devices = result.get("devices")
        if not isinstance(devices, list):
            raise RuntimeError("BACnet C Worker discovery response has no devices array")
        enriched = []
        for item in devices:
            if not isinstance(item, dict):
                continue
            device = dict(item)
            vendor_id = device.get("vendor_id")
            identity = self.identity_resolver.resolve(
                protocol="bacnet/ip",
                vendor_id=vendor_id if isinstance(vendor_id, (str, int))
                and not isinstance(vendor_id, bool) else None,
            )
            device["identity"] = {
                "manufacturer": identity.manufacturer,
                "model": identity.model,
                "device_type": identity.device_type,
                "firmware_revision": identity.firmware_revision,
                "manufacturer_source": identity.manufacturer_source,
                "model_source": identity.model_source,
                "confidence": identity.confidence.value,
                "evidence": [
                    {
                        "field": evidence.field,
                        "value": evidence.value,
                        "source": evidence.source,
                        "confidence": evidence.confidence.value,
                        "protocol": evidence.protocol,
                    }
                    for evidence in identity.evidence
                ],
            }
            enriched.append(device)
        result = dict(result)
        result["devices"] = enriched
        return result

    def poll_once(self) -> dict:
        rows = []
        if self._closed:
            reason = "BACnet C Worker adapter is closed"
            return self._result([
                self._mark_failure(binding["point_id"], reason) for binding in self.bindings
            ])
        status_cache: dict[tuple, list[bool] | None] = {}
        for binding in self.bindings:
            point_id = binding["point_id"]
            key = (str(binding["address"][0]), int(binding["address"][1]),
                   int(binding["device_instance"]))
            object_key = (key, int(binding["object_type"]), int(binding["object_instance"]))
            try:
                worker = self._workers[key]
                response = self._read_with_recovery(key, {
                    "host": key[0], "device_instance": key[2],
                    "object_type": int(binding["object_type"]),
                    "object_instance": int(binding["object_instance"]),
                    "property_id": int(binding.get("property_id", 85)),
                    "timeout_ms": self.timeout_ms,
                })
                value = self._decode_typed_value(response.get("typed_value"))
                value = self._apply_scale(value, binding)
                if object_key not in status_cache:
                    if int(binding.get("property_id", 85)) == 111:
                        status_cache[object_key] = (
                            value if isinstance(value, list) and len(value) == 4
                            and all(isinstance(flag, bool) for flag in value) else None
                        )
                    else:
                        status_cache[object_key] = self._read_status_flags(worker, key, binding)
                flags = status_cache[object_key]
                quality = self._quality_from_status_flags(flags)
                alarm_error = None
                if flags is not None:
                    alarm_error = self._forward_in_alarm(binding, flags)
                    if alarm_error:
                        self._alarm_errors[point_id] = alarm_error
                    else:
                        self._alarm_errors.pop(point_id, None)
                sample = self.point_runtime.publish(
                    point_id, value, quality=quality,
                    source_driver_id=self.driver_instance_id,
                )
                self._last_errors.pop(point_id, None)
                self._success_count += 1
                row = {
                    "point_id": point_id, "ok": True,
                    "value": sample.value, "quality": sample.quality,
                    "in_alarm": flags[0] if flags is not None else None,
                }
                if alarm_error:
                    row["alarm_error"] = alarm_error
                rows.append(row)
            except BacnetCWorkerConfigurationError as exc:
                rows.append(self._mark_failure(
                    point_id, f"{type(exc).__name__}: {exc}",
                    quality=self._PointQuality.BAD_CONFIGURATION,
                ))
            except Exception as exc:
                rows.append(self._mark_failure(
                    point_id, f"{type(exc).__name__}: {exc}",
                    quality=self._PointQuality.BAD_COMMUNICATION,
                ))
        return self._result(rows)

    def _mark_failure(self, point_id: str, error: str, *, quality=None) -> dict:
        self._last_errors[point_id] = error[:1024]
        self._failure_count += 1
        try:
            sample = self.point_runtime.mark_quality(
                point_id, quality or self._PointQuality.BAD_COMMUNICATION,
                source_driver_id=self.driver_instance_id,
            )
            return {"point_id": point_id, "ok": False, "value": sample.value,
                    "quality": sample.quality, "error": error[:1024]}
        except Exception as exc:
            return {"point_id": point_id, "ok": False, "quality": "UNKNOWN",
                    "error": error[:1024],
                    "quality_error": f"{type(exc).__name__}: {exc}"[:1024]}

    def _result(self, rows: list[dict]) -> dict:
        return {
            "driver_instance_id": self.driver_instance_id, "polled": len(rows),
            "success_count": self._success_count, "failure_count": self._failure_count,
            "results": rows,
        }

    def diagnostics(self) -> dict:
        return {
            "driver_id": "bacnet-ip", "mode": "C_BACNET_READ_ONLY",
            "write_supported": False, "configured_points": len(self.bindings),
            "worker_count": len(self._workers),
            "worker_generations": {f"{host}:{port}/{device}": generation
                                   for (host, port, device), generation in self._worker_generations.items()},
            "restart_attempts": {f"{host}:{port}/{device}": attempts
                                 for (host, port, device), attempts in self._restart_attempts.items()},
            "success_count": self._success_count, "failure_count": self._failure_count,
            "last_errors": dict(self._last_errors),
            "status_flag_errors": dict(self._status_flag_errors),
            "alarm_errors": dict(self._alarm_errors),
            "workers": {f"{host}:{port}/{device}": worker.diagnostics()
                        for (host, port, device), worker in self._workers.items()},
        }

    def close(self) -> None:
        if self._closed:
            return
        errors = []
        workers = list(self._workers.values()) + list(self._orphaned_workers)
        for worker in workers:
            try:
                worker.close()
            except Exception as exc:
                errors.append(exc)
            if self._worker_process_alive(worker):
                errors.append(RuntimeError(
                    "BACnet C Worker process termination could not be confirmed"
                ))
        for binding in self.bindings:
            try:
                self.point_runtime.mark_quality(
                    binding["point_id"], self._PointQuality.STALE,
                    source_driver_id=self.driver_instance_id,
                )
            except Exception as exc:
                errors.append(exc)
        self._closed = not errors
        if errors:
            raise RuntimeError(
                "BACnet C Worker shutdown/quality transition failed: "
                + "; ".join(f"{type(exc).__name__}: {exc}" for exc in errors)
            )
