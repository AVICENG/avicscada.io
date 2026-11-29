"""Read-only Modbus C Worker adapter publishing into the shared Point Runtime.

This adapter handles only Modbus TCP/RTU. It does not contain BACnet, KNX,
Python protocol clients, or protocol-engine fallback paths.
"""
from __future__ import annotations

from math import isfinite
import time
from typing import Any

from avic_core.drivers.native_worker import NativeDriverWorker
from avic_core.drivers.value_conversion import decode_registers


class NativeWorkerConfigurationError(ValueError):
    """A Modbus binding/configuration error, not a field communication failure."""


class NativeWorkerPointAdapter:
    """One isolated native C Modbus Worker per DriverInstance and generation."""

    def __init__(
        self, *, worker_command, core, driver_instance_id: str,
        protocol: str, config: dict[str, Any], bindings: list[dict[str, Any]],
        installation_id: str, project_id: str, station_id: str,
        generation: int = 1, timeout_seconds: float = 5.0,
        worker_mode: str = "C_LIBMODBUS_READ_ONLY",
    ) -> None:
        from avic_core.domain.models import PointQuality

        if protocol not in {"modbus-tcp", "modbus-rtu"}:
            raise ValueError("Native Modbus adapter accepts only Modbus TCP/RTU")
        if not bindings:
            raise ValueError("Native Modbus Worker requires at least one point binding")
        point_ids = [str(item.get("point_id", "")) for item in bindings]
        if any(not point_id.strip() for point_id in point_ids) or len(set(point_ids)) != len(point_ids):
            raise NativeWorkerConfigurationError("Modbus bindings require unique non-empty point_id values")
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
        self._worker_config = {
            key: value for key, value in config.items()
            if key not in {"bindings", "poll_interval_seconds", "project_id", "station_id", "engine"}
        }
        self._worker_config["protocol"] = protocol
        if protocol == "modbus-rtu":
            default_unit_id = self._config.get("unit_id", 1)
            if isinstance(default_unit_id, bool) or not isinstance(default_unit_id, int) or not 1 <= default_unit_id <= 247:
                raise NativeWorkerConfigurationError("Modbus RTU default Unit ID must be in range 1..247")
            resolved_unit_ids = sorted({
                int(binding.get("unit_id") if binding.get("unit_id") is not None else default_unit_id)
                for binding in self.bindings
            })
            if any(not 1 <= unit_id <= 247 for unit_id in resolved_unit_ids):
                raise NativeWorkerConfigurationError("Modbus RTU binding Unit ID must be in range 1..247")
            supplied_unit_ids = self._config.get("unit_ids")
            if supplied_unit_ids is not None:
                if (not isinstance(supplied_unit_ids, (list, tuple))
                        or any(type(value) is not int or not 1 <= value <= 247 for value in supplied_unit_ids)
                        or len(set(supplied_unit_ids)) != len(supplied_unit_ids)
                        or sorted(supplied_unit_ids) != resolved_unit_ids):
                    raise NativeWorkerConfigurationError("Modbus RTU worker Unit ID allowlist must exactly match configured bindings")
            self._config["unit_ids"] = resolved_unit_ids
            self._worker_config["unit_ids"] = resolved_unit_ids
        self._restart_count = 0
        self._restart_attempts = 0
        self._next_restart_at = 0.0
        self._last_restart_error: str | None = None
        self._last_restart_at: float | None = None
        self._worker = self._create_worker()
        self._worker.start(self._worker_config)

    def _create_worker(self) -> NativeDriverWorker:
        return NativeDriverWorker(
            self._worker_command, installation_id=self._installation_id,
            project_id=self._project_id, station_id=self._station_id,
            driver_instance_id=self.driver_instance_id, generation=self._worker_generation,
            timeout_seconds=self._worker_timeout,
        )

    def read_device_identification(self, unit_id: int | None = None,
                                   read_code: int = 1) -> dict[str, Any]:
        """Read basic/regular/extended MEI 0x2B/0x0E identity via the C Worker."""
        if isinstance(read_code, bool) or not isinstance(read_code, int) or read_code not in (1, 2, 3):
            raise NativeWorkerConfigurationError("Modbus MEI read_code must be 1 (basic), 2 (regular), or 3 (extended)")
        selected_unit = self._config.get("unit_id", 1) if unit_id is None else unit_id
        if isinstance(selected_unit, bool) or not isinstance(selected_unit, int) or not 0 <= selected_unit <= 247:
            raise NativeWorkerConfigurationError("Modbus Unit ID must be in range 0..247 for TCP or 1..247 for RTU")
        if self.protocol == "modbus-rtu" and selected_unit not in set(self._config.get("unit_ids", [])):
            raise NativeWorkerConfigurationError("Requested Unit ID is outside the configured RTU bus allowlist")
        request = {
            "protocol": self.protocol,
            "unit_id": selected_unit,
            "timeout_ms": int(float(self._config.get("timeout", 2.0)) * 1000),
            "read_code": read_code,
        }
        if self.protocol == "modbus-tcp":
            request.update({"host": self._config["host"], "port": int(self._config.get("port", 502))})
        else:
            request.update({
                "serial_port": self._config["serial_port"],
                "baud_rate": int(self._config["baud_rate"]),
                "parity": self._config["parity"],
                "data_bits": int(self._config.get("data_bits", 8)),
                "stop_bits": int(self._config.get("stop_bits", 1)),
                "rts_mode": self._config.get("rts_mode", "none"),
            })
        result = self._worker.read_device_identification(request)
        payload = result.get("result")
        if not isinstance(payload, dict) or not isinstance(payload.get("objects"), list):
            raise NativeWorkerConfigurationError("C Worker returned an invalid Modbus MEI result")
        return payload

    def _schedule_restart_retry(self, now: float) -> None:
        delays = (0.25, 0.5, 1.0)
        delay = delays[self._restart_attempts] if self._restart_attempts < len(delays) else 60.0
        self._restart_attempts = min(self._restart_attempts + 1, len(delays))
        self._next_restart_at = now + delay

    def _ensure_worker_available(self) -> bool:
        """Restart a failed process only after it is confirmed dead."""
        if self._closed:
            return False
        diagnostics = self._worker.diagnostics()
        if diagnostics.get("process_alive", False) and diagnostics.get("started", True):
            return True
        now = time.monotonic()
        if now < self._next_restart_at:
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

    def _plan_modbus_batches(self, bindings: tuple[dict[str, Any], ...] | list[dict[str, Any]]) -> list[dict[str, Any]]:
        """Merge only overlapping/adjacent reads with the same Unit ID and function code.

        Modbus limits are 2,000 bits (FC01/02) and 125 registers (FC03/04).
        Gaps are never read speculatively: this avoids touching undocumented or
        side-effectful device address ranges.
        """
        limits = {1: 2000, 2: 2000, 3: 125, 4: 125}
        ordered = []
        configured_unit_ids = set(int(value) for value in self._config.get("unit_ids", []))
        default_unit_id = int(self._config.get("unit_id", 1))
        for binding in bindings:
            function = int(binding["function"])
            address = int(binding["address"])
            count = int(binding.get("count", 1))
            unit_id = int(binding.get("unit_id") if binding.get("unit_id") is not None else default_unit_id)
            if self.protocol == "modbus-rtu":
                if not 1 <= unit_id <= 247:
                    raise NativeWorkerConfigurationError("Modbus RTU Unit ID must be in range 1..247")
                if configured_unit_ids and unit_id not in configured_unit_ids:
                    raise NativeWorkerConfigurationError("Modbus RTU binding Unit ID is not in the configured bus allowlist")
            elif binding.get("unit_id") is not None:
                raise NativeWorkerConfigurationError("Per-binding Unit ID is supported only for Modbus RTU")
            if function not in limits or address < 0 or count < 1 or address + count > 65536:
                raise NativeWorkerConfigurationError("Invalid Modbus function/address/count")
            if function in (1, 2) and count != 1:
                raise NativeWorkerConfigurationError("A point binding for FC01/02 must request exactly one bit")
            if count > limits[function]:
                raise NativeWorkerConfigurationError("Modbus point binding exceeds protocol read limit")
            ordered.append((unit_id, function, address, address + count, binding))
        ordered.sort(key=lambda item: (item[0], item[1], item[2], item[3]))
        batches: list[dict[str, Any]] = []
        for unit_id, function, start, end, binding in ordered:
            limit = limits[function]
            if (batches and batches[-1]["unit_id"] == unit_id
                    and batches[-1]["function"] == function
                    and start <= batches[-1]["address"] + batches[-1]["count"]
                    and max(batches[-1]["address"] + batches[-1]["count"], end)
                        - batches[-1]["address"] <= limit):
                batch = batches[-1]
                batch["count"] = max(batch["address"] + batch["count"], end) - batch["address"]
                batch["bindings"].append(binding)
            else:
                batches.append({
                    "unit_id": unit_id, "function": function,
                    "address": start, "count": end - start,
                    "bindings": [binding],
                })
        return batches

    def _read_modbus_range(self, unit_id: int, function: int, address: int, count: int) -> list[Any]:
        request = {
            "protocol": self.protocol,
            "unit_id": int(unit_id),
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
        errors_by_point: dict[str, Exception] = {}
        batches = self._plan_modbus_batches(self.bindings)
        self._modbus_batches_last_poll = len(batches)
        for batch in batches:
            self._modbus_batch_requests += 1
            try:
                values = self._read_modbus_range(
                    batch["unit_id"], batch["function"], batch["address"], batch["count"])
                for binding in batch["bindings"]:
                    point_id = binding["point_id"]
                    values_by_point[point_id] = self._decode_modbus_binding(binding, batch, values)
            except Exception as exc:
                for binding in batch["bindings"]:
                    errors_by_point[binding["point_id"]] = exc
        return values_by_point, errors_by_point

    def poll_once(self) -> dict:
        if not self._ensure_worker_available():
            reason = self._last_restart_error or "Native Worker unavailable; recovery is waiting"
            rows = [self._mark_failure(binding["point_id"], reason) for binding in self.bindings]
            return self._result(rows)

        values_by_point: dict[str, Any] = {}
        errors_by_point: dict[str, Exception] = {}
        try:
            values_by_point, errors_by_point = self._poll_modbus_batches()
        except Exception as exc:
            errors_by_point = {binding["point_id"]: exc for binding in self.bindings}

        rows = []
        for binding in self.bindings:
            point_id = binding["point_id"]
            try:
                if point_id in errors_by_point:
                    raise errors_by_point[point_id]
                if point_id not in values_by_point:
                    raise ValueError("Modbus batch did not return this point")
                sample = self.point_runtime.publish(
                    point_id, values_by_point[point_id],
                    quality=self._PointQuality.GOOD,
                    source_driver_id=self.driver_instance_id,
                )
                self._last_errors.pop(point_id, None)
                self._success_count += 1
                rows.append({
                    "point_id": point_id, "ok": True,
                    "value": sample.value, "quality": sample.quality,
                })
            except Exception as exc:
                message = f"{type(exc).__name__}: {exc}"
                quality = (
                    self._PointQuality.BAD_CONFIGURATION
                    if isinstance(exc, NativeWorkerConfigurationError)
                    else self._PointQuality.BAD_COMMUNICATION
                )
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
