"""Read-only isolated-worker adapter for AVIC Point Runtime.

The historical RustDriverWorker class is a protocol-agnostic process supervisor;
Modbus traffic is executed by the native C libmodbus Worker. This adapter owns
binding lookup, type conversion, quality transitions and Point Runtime publication.
"""
from __future__ import annotations

from math import isfinite
import ipaddress
import time
from typing import Any

from avic_core.drivers.rust_worker import RustDriverWorker
from avic_core.network.modbus_tcp import decode_registers


_BACNET_OBJECT_TYPE_NAMES = {
    0: "AnalogInput", 1: "AnalogOutput", 2: "AnalogValue",
    3: "BinaryInput", 4: "BinaryOutput", 5: "BinaryValue",
    6: "Calendar", 7: "Command", 8: "Device", 9: "EventEnrollment",
    10: "File", 11: "Group", 12: "Loop", 13: "MultiStateInput",
    14: "MultiStateOutput", 15: "NotificationClass", 16: "Program",
    17: "Schedule", 18: "Averaging", 19: "MultiStateValue",
    20: "TrendLog", 21: "LifeSafetyPoint", 22: "LifeSafetyZone",
    23: "Accumulator", 24: "PulseConverter", 25: "EventLog",
    26: "GlobalGroup", 27: "TrendLogMultiple", 28: "LoadControl",
    29: "StructuredView", 30: "AccessDoor",
}


class RustDriverConfigurationError(ValueError):
    """Binding/configuration error, not a field communication failure."""


class RustDriverPointAdapter:
    """Common Point Runtime adapter for isolated Modbus/BACnet/KNX worker reads."""

    def __init__(self, *, worker_command, core, driver_instance_id: str,
                 protocol: str, config: dict[str, Any], bindings: list[dict[str, Any]],
                 installation_id: str, project_id: str, station_id: str,
                 generation: int = 1, timeout_seconds: float = 5.0, worker_mode: str = "RUST_WORKER_READ_ONLY",
                 restart_max_attempts: int = 3,
                 restart_backoff_seconds: tuple[float, ...] = (0.25, 0.5, 1.0)) -> None:
        from avic_core.domain.models import PointQuality

        if protocol not in {"modbus-tcp", "modbus-rtu", "bacnet-ip", "knxnet-ip"}:
            raise ValueError("unsupported Rust driver protocol")
        if not bindings:
            raise ValueError("Rust driver requires at least one point binding")
        point_ids = [item.get("point_id") for item in bindings]
        if any(not isinstance(point_id, str) or not point_id.strip() for point_id in point_ids):
            raise ValueError("worker point bindings require non-empty point_id values")
        if len(set(point_ids)) != len(point_ids):
            raise ValueError("duplicate point_id in worker binding map")
        self.protocol = protocol
        self.worker_mode = worker_mode
        self.core = core
        self._config = dict(config)
        self.point_runtime = core.point_runtime
        self.driver_instance_id = driver_instance_id
        self.bindings = tuple(dict(item) for item in bindings)
        self._last_errors: dict[str, str] = {}
        self._success_count = 0
        self._failure_count = 0
        self._modbus_batch_requests = 0
        self._modbus_batches_last_poll = 0
        self._closed = False
        self._PointQuality = PointQuality
        self._worker_command = tuple(worker_command)
        self._installation_id = installation_id
        self._project_id = project_id
        self._station_id = station_id
        self._worker_generation = int(generation)
        self._worker_timeout = max(8.0, float(timeout_seconds), float(config.get("timeout") or 2.0) * 2.0 + 2.0)
        self._worker_config = {k: v for k, v in config.items() if k not in {"bindings", "poll_interval_seconds", "project_id", "station_id", "engine"}}
        self._worker_config["protocol"] = protocol
        if isinstance(restart_max_attempts, bool) or not isinstance(restart_max_attempts, int) or restart_max_attempts < 1:
            raise ValueError("restart_max_attempts must be a positive integer")
        backoff = tuple(float(value) for value in restart_backoff_seconds)
        if not backoff or any(not isfinite(value) or value <= 0 for value in backoff):
            raise ValueError("restart_backoff_seconds must contain positive finite delays")
        self._restart_max_attempts = restart_max_attempts
        self._restart_backoff_seconds = backoff
        self._restart_count = 0
        self._restart_attempts = 0
        self._restart_exhausted = False
        self._next_restart_at = 0.0
        self._last_restart_error: str | None = None
        self._last_restart_at: float | None = None
        self._worker = self._create_worker()
        self._worker.start(self._worker_config)

    def _create_worker(self) -> RustDriverWorker:
        return RustDriverWorker(
            self._worker_command, installation_id=self._installation_id,
            project_id=self._project_id, station_id=self._station_id,
            driver_instance_id=self.driver_instance_id, generation=self._worker_generation,
            timeout_seconds=self._worker_timeout,
        )

    def _schedule_restart_retry(self, now: float) -> None:
        """Apply bounded 250/500/1000 ms recovery backoff; fail closed at the limit."""
        if self._restart_attempts >= self._restart_max_attempts - 1:
            self._restart_attempts += 1
            self._restart_exhausted = True
            self._next_restart_at = 0.0
            return
        # The 250 ms initial quiet period has already elapsed; after a failed
        # spawn use the next bounded delay (500 ms, then 1 s).
        delay_index = min(self._restart_attempts + 1, len(self._restart_backoff_seconds) - 1)
        self._restart_attempts += 1
        self._next_restart_at = now + self._restart_backoff_seconds[delay_index]

    def _ensure_worker_available(self) -> bool:
        """Restart a failed process only after it is confirmed dead."""
        if self._closed or self._restart_exhausted:
            return False
        diagnostics = self._worker.diagnostics()
        if (diagnostics.get("process_alive", False) and diagnostics.get("started", True)
                and not diagnostics.get("reader_failed", False)
                and not diagnostics.get("fenced", False)):
            return True
        now = time.monotonic()
        if now < self._next_restart_at:
            return False
        # Fence recovery with an initial 250 ms quiet period before the first
        # replacement process. Subsequent failed spawns use 500 ms and 1 s.
        if self._restart_attempts == 0 and self._next_restart_at == 0.0:
            self._next_restart_at = now + self._restart_backoff_seconds[0]
            return False
        try:
            self._worker.close()
        except Exception as exc:
            if self._worker.diagnostics().get("process_alive", False):
                self._last_restart_error = f"previous Worker is still alive; restart withheld: {type(exc).__name__}: {exc}"[:1024]
                self._schedule_restart_retry(now)
                return False
        if self._worker.diagnostics().get("process_alive", False):
            self._last_restart_error = "previous Worker process remains alive; restart withheld"
            self._schedule_restart_retry(now)
            return False
        self._worker_generation += 1
        candidate = self._create_worker()
        try:
            candidate.start(self._worker_config)
        except Exception as exc:
            try:
                candidate.close()
            except Exception:
                pass
            self._last_restart_error = f"{type(exc).__name__}: {exc}"[:1024]
            self._schedule_restart_retry(now)
            return False
        self._worker = candidate
        self._restart_count += 1
        self._restart_attempts = 0
        self._restart_exhausted = False
        self._next_restart_at = 0.0
        self._last_restart_error = None
        self._last_restart_at = now
        return True

    def _mark_failure(self, point_id: str, error: str, quality=None) -> dict:
        quality = quality or self._PointQuality.BAD_COMMUNICATION
        self._last_errors[point_id] = error
        self._failure_count += 1
        try:
            sample = self.point_runtime.mark_quality(
                point_id, quality, source_driver_id=self.driver_instance_id)
            return {"point_id": point_id, "ok": False, "value": sample.value,
                    "quality": sample.quality, "error": error}
        except Exception as exc:
            return {"point_id": point_id, "ok": False, "quality": "UNKNOWN",
                    "error": error, "quality_error": f"{type(exc).__name__}: {exc}"}

    @staticmethod
    def _scaled(value: Any, scale: float, offset: float) -> Any:
        if isinstance(value, bool):
            if scale != 1.0 or offset != 0.0:
                raise ValueError("scale/offset is not valid for boolean protocol values")
            return value
        if isinstance(value, (int, float)):
            if not isfinite(float(value)):
                raise ValueError("protocol value is not finite")
            result = float(value) * float(scale) + float(offset)
            if not isfinite(result):
                raise ValueError("scaled protocol value is not finite")
            return result
        if scale != 1.0 or offset != 0.0:
            raise ValueError("scale/offset requires numeric protocol values")
        return value

    @staticmethod
    def _plan_modbus_batches(bindings: tuple[dict[str, Any], ...] | list[dict[str, Any]]) -> list[dict[str, Any]]:
        """Merge only overlapping/adjacent reads with the same function code.

        Modbus limits are 2,000 bits (FC01/02) and 125 registers (FC03/04).
        Gaps are never read speculatively: this avoids touching undocumented or
        side-effectful device address ranges.
        """
        limits = {1: 2000, 2: 2000, 3: 125, 4: 125}
        ordered = []
        for binding in bindings:
            function = int(binding["function"])
            address = int(binding["address"])
            count = int(binding.get("count", 1))
            if function not in limits or address < 0 or count < 1 or address + count > 65536:
                raise RustDriverConfigurationError("Invalid Modbus function/address/count")
            if function in (1, 2) and count != 1:
                raise RustDriverConfigurationError("A point binding for FC01/02 must request exactly one bit")
            if count > limits[function]:
                raise RustDriverConfigurationError("Modbus point binding exceeds protocol read limit")
            ordered.append((function, address, address + count, binding))
        ordered.sort(key=lambda item: (item[0], item[1], item[2]))
        batches: list[dict[str, Any]] = []
        for function, start, end, binding in ordered:
            limit = limits[function]
            if (batches and batches[-1]["function"] == function
                    and start <= batches[-1]["address"] + batches[-1]["count"]
                    and max(batches[-1]["address"] + batches[-1]["count"], end)
                        - batches[-1]["address"] <= limit):
                batch = batches[-1]
                batch["count"] = max(batch["address"] + batch["count"], end) - batch["address"]
                batch["bindings"].append(binding)
            else:
                batches.append({
                    "function": function, "address": start, "count": end - start,
                    "bindings": [binding],
                })
        return batches

    def _read_modbus_range(self, function: int, address: int, count: int) -> list[Any]:
        request = {
            "protocol": self.protocol,
            "unit_id": int(self._config.get("unit_id", 1)),
            "timeout_ms": int(float(self._config.get("timeout", 2.0)) * 1000),
            "function": function, "address": address, "count": count,
        }
        if self.protocol == "modbus-tcp":
            request.update({
                "host": self._config["host"],
                "port": int(self._config.get("port", 502)),
            })
        else:
            request.update({
                "serial_port": self._config["serial_port"],
                "baud_rate": int(self._config["baud_rate"]),
                "parity": self._config["parity"],
                "data_bits": int(self._config["data_bits"]),
                "stop_bits": int(self._config["stop_bits"]),
                "rts_mode": self._config.get("rts_mode", "none"),
            })
        response = self._worker.read(request)
        values = response.get("result", {}).get("values")
        if not isinstance(values, list) or len(values) != count:
            raise ValueError("Modbus worker returned an invalid range length")
        if function in (1, 2) and any(not isinstance(value, bool) for value in values):
            raise ValueError("Modbus worker returned non-boolean bit values")
        if function in (3, 4) and any(isinstance(value, bool) or not isinstance(value, int)
                                     or value < 0 or value > 65535 for value in values):
            raise ValueError("Modbus worker returned invalid register values")
        return values

    def _decode_modbus_binding(self, binding: dict[str, Any], batch: dict[str, Any],
                               values: list[Any]) -> Any:
        offset = int(binding["address"]) - int(batch["address"])
        count = int(binding.get("count", 1))
        selected = values[offset:offset + count]
        if len(selected) != count:
            raise ValueError("Modbus batch did not cover the configured point")
        function = int(binding["function"])
        if function in (1, 2):
            return selected[0]
        value = decode_registers(
            selected, binding.get("data_type", "uint16"),
            byte_order=binding.get("byte_order", "big"),
            word_order=binding.get("word_order", "big"),
        )
        return self._scaled(value, float(binding.get("scale", 1.0)),
                            float(binding.get("offset", 0.0)))

    def _poll_modbus_batches(self) -> tuple[dict[str, Any], dict[str, Exception]]:
        values_by_point: dict[str, Any] = {}
        errors_by_point: dict[str, str] = {}
        batches = self._plan_modbus_batches(self.bindings)
        self._modbus_batches_last_poll = len(batches)
        for batch in batches:
            self._modbus_batch_requests += 1
            try:
                values = self._read_modbus_range(
                    batch["function"], batch["address"], batch["count"])
                for binding in batch["bindings"]:
                    point_id = binding["point_id"]
                    values_by_point[point_id] = self._decode_modbus_binding(binding, batch, values)
            except Exception as exc:
                for binding in batch["bindings"]:
                    errors_by_point[binding["point_id"]] = exc
        return values_by_point, errors_by_point

    def _read_bacnet_batch(self, address: tuple[str, int], device_instance: int) -> dict[tuple[str, int, int], Any]:
        result = self._worker.read({
            "protocol": "bacnet-ip", "address": f"{address[0]}:{int(address[1])}",
            "local_bind": f"{self._config['local_address']}:{int(self._config.get('udp_port', 47808))}",
            "timeout_ms": int(float(self._config.get("timeout", 3.0)) * 1000),
            "device_instance": int(device_instance),
        }).get("result", {})
        device = result.get("device", {})
        if int(device.get("device_instance", -1)) != int(device_instance):
            raise ValueError("BACnet worker returned a different Device Instance")
        objects = result.get("objects")
        if not isinstance(objects, list):
            raise ValueError("Rust BACnet worker returned no object list")
        values = {}
        for obj in objects:
            if not isinstance(obj, dict):
                continue
            key = (str(obj.get("object_type_name")), int(obj.get("object_instance", -1)),
                   int(device_instance))
            if obj.get("present_value") is not None:
                values[key] = {
                    "value": obj["present_value"],
                    "status_flags": obj.get("status_flags"),
                    "units": obj.get("units"),
                }
        return values

    def _read_knx(self, binding: dict[str, Any]) -> Any:
        raw = int(binding["group_address"])
        group_address = f"{(raw >> 11) & 0x1f}/{(raw >> 8) & 0x07}/{raw & 0xff}"
        gateway_ip = ipaddress.ip_address(self._config["gateway_host"])
        local_ip = ipaddress.ip_address(self._config["local_host"])
        gateway_port = int(self._config.get("gateway_port", 3671))
        local_port = int(self._config.get("local_port", 0))
        gateway = f"[{gateway_ip}]:{gateway_port}" if gateway_ip.version == 6 else f"{gateway_ip}:{gateway_port}"
        local_bind = f"[{local_ip}]:{local_port}" if local_ip.version == 6 else f"{local_ip}:{local_port}"
        result = self._worker.read({
            "protocol": "knxnet-ip", "gateway": gateway, "local_bind": local_bind,
            "group_address": group_address, "dpt": binding["datapoint_type"],
            "timeout_ms": int(float(self._config.get("timeout", 1.0)) * 1000),
        }).get("result", {})
        if "value" not in result:
            raise ValueError("Rust KNX worker returned no value")
        return result["value"]

    def poll_once(self) -> dict:
        if not self._ensure_worker_available():
            reason = self._last_restart_error or "Worker unavailable; automatic recovery is waiting"
            rows = [self._mark_failure(binding["point_id"], reason) for binding in self.bindings]
            return self._result(rows)

        # BACnet object lists are fetched once per unique device per poll.
        bacnet_values_by_device: dict[tuple[str, int, int], dict] = {}
        bacnet_errors: dict[tuple[str, int, int], str] = {}
        if self.protocol == "bacnet-ip":
            groups = {}
            for binding in self.bindings:
                address = tuple(binding["address"])
                device_instance = int(binding["device_instance"])
                key = (str(address[0]), int(address[1]), device_instance)
                groups.setdefault(key, (address, device_instance))
            for key, (address, device_instance) in groups.items():
                try:
                    bacnet_values_by_device[key] = self._read_bacnet_batch(address, device_instance)
                except Exception as exc:
                    bacnet_errors[key] = f"{type(exc).__name__}: {exc}"

        modbus_values_by_point: dict[str, Any] = {}
        modbus_errors_by_point: dict[str, Exception] = {}
        if self.protocol in {"modbus-tcp", "modbus-rtu"}:
            try:
                modbus_values_by_point, modbus_errors_by_point = self._poll_modbus_batches()
            except Exception as exc:
                modbus_errors_by_point = {binding["point_id"]: exc for binding in self.bindings}

        rows = []
        for binding in self.bindings:
            point_id = binding["point_id"]
            try:
                if self.protocol in {"modbus-tcp", "modbus-rtu"}:
                    if point_id in modbus_errors_by_point:
                        raise modbus_errors_by_point[point_id]
                    if point_id not in modbus_values_by_point:
                        raise ValueError("Modbus batch did not return this point")
                    value = modbus_values_by_point[point_id]
                elif self.protocol == "bacnet-ip":
                    address = tuple(binding["address"])
                    device_instance = int(binding["device_instance"])
                    device_key = (str(address[0]), int(address[1]), device_instance)
                    if device_key in bacnet_errors:
                        raise RuntimeError(bacnet_errors[device_key])
                    if int(binding.get("property_id", 85)) != 85 or binding.get("array_index") is not None:
                        raise RustDriverConfigurationError("Rust BACnet adapter currently supports Present_Value (property 85) without array index")
                    name = _BACNET_OBJECT_TYPE_NAMES.get(int(binding["object_type"]))
                    if name is None:
                        raise RustDriverConfigurationError(f"Unsupported BACnet object type code: {binding['object_type']}")
                    key = (name, int(binding["object_instance"]), device_instance)
                    bacnet_values = bacnet_values_by_device.get(device_key, {})
                    if key not in bacnet_values:
                        raise RustDriverConfigurationError(f"BACnet object {name}:{binding['object_instance']} has no Present_Value")
                    object_data = bacnet_values[key]
                    value = self._scaled(
                        object_data["value"], float(binding.get("scale", 1.0)),
                        float(binding.get("offset", 0.0)))
                    flags = object_data.get("status_flags")
                    if not isinstance(flags, list) or len(flags) != 4 or any(not isinstance(flag, bool) for flag in flags):
                        sample_quality = self._PointQuality.UNCERTAIN
                    elif flags[3]:  # BACnet out_of_service
                        sample_quality = self._PointQuality.DISABLED
                    elif flags[1]:  # BACnet fault
                        sample_quality = self._PointQuality.BAD_COMMUNICATION
                    elif flags[2]:  # overridden
                        sample_quality = self._PointQuality.UNCERTAIN
                    else:
                        sample_quality = self._PointQuality.GOOD
                else:
                    value = self._read_knx(binding)
                    sample_quality = self._PointQuality.GOOD
                if self.protocol in {"modbus-tcp", "modbus-rtu"}:
                    sample_quality = self._PointQuality.GOOD
                sample = self.point_runtime.publish(
                    point_id, value, quality=sample_quality,
                    source_driver_id=self.driver_instance_id)
                self._last_errors.pop(point_id, None)
                self._success_count += 1
                rows.append({"point_id": point_id, "ok": True,
                             "value": sample.value, "quality": sample.quality})
            except Exception as exc:
                message = f"{type(exc).__name__}: {exc}"
                quality = self._PointQuality.BAD_CONFIGURATION if isinstance(exc, RustDriverConfigurationError) else self._PointQuality.BAD_COMMUNICATION
                rows.append(self._mark_failure(point_id, message, quality=quality))
        return self._result(rows)

    def _result(self, rows: list[dict]) -> dict:
        return {"driver_instance_id": self.driver_instance_id, "polled": len(rows),
                "success_count": self._success_count, "failure_count": self._failure_count,
                "results": rows}

    def diagnostics(self) -> dict:
        return {"driver_id": self.protocol, "mode": self.worker_mode,
                "write_supported": False, "configured_points": len(self.bindings),
                "success_count": self._success_count, "failure_count": self._failure_count,
                "modbus_batch_requests": self._modbus_batch_requests,
                "modbus_batches_last_poll": self._modbus_batches_last_poll,
                "last_errors": dict(self._last_errors),
                "recovery": {
                    "restart_count": self._restart_count,
                    "restart_attempts": self._restart_attempts,
                    "restart_max_attempts": self._restart_max_attempts,
                    "restart_exhausted": self._restart_exhausted,
                    "restart_backoff_seconds": list(self._restart_backoff_seconds),
                    "worker_generation": self._worker_generation,
                    "last_restart_error": self._last_restart_error,
                    "next_retry_in_seconds": max(0.0, self._next_restart_at - time.monotonic()),
                },
                "worker": self._worker.diagnostics()}

    def close(self) -> None:
        if self._closed:
            return
        close_error = None
        try:
            self._worker.close()
            self._closed = True
        except Exception as exc:
            self._closed = False
            close_error = exc
        for binding in self.bindings:
            try:
                self.point_runtime.mark_quality(
                    binding["point_id"], self._PointQuality.STALE,
                    source_driver_id=self.driver_instance_id,
                )
            except Exception as exc:
                close_error = close_error or exc
        if close_error is not None:
            raise close_error
