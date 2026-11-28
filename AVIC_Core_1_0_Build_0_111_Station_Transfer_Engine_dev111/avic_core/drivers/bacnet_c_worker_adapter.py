"""BACnet/IP C Worker adapter publishing bound values into Point Runtime.

One isolated C Worker is created per unique IPv4 endpoint + Device Instance.
The adapter owns binding validation, typed conversion and quality publication;
the C Worker owns BACnet transport and application-tag decoding.
"""
from __future__ import annotations

from math import isfinite
from typing import Any, Callable

from avic_core.drivers.rust_worker import RustDriverWorker


class BacnetCWorkerConfigurationError(ValueError):
    """A binding cannot be represented by the first BACnet C Worker contract."""


class BacnetCWorkerPointAdapter:
    """Read-only BACnet C Worker adapter; quality stays UNCERTAIN until flags are read."""

    def __init__(
        self, *, worker_command, core, driver_instance_id: str,
        bindings: list[dict[str, Any]], installation_id: str, project_id: str,
        station_id: str, generation: int = 1, timeout_seconds: float = 3.0,
        worker_factory: Callable[..., Any] = RustDriverWorker,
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
        self.bindings = tuple(dict(item) for item in bindings)
        self._workers: dict[tuple[str, int, int], Any] = {}
        self._last_errors: dict[str, str] = {}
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
                worker = self._worker_factory(
                    self.worker_command,
                    installation_id=self.installation_id,
                    project_id=self.project_id,
                    station_id=self.station_id,
                    driver_instance_id=self.driver_instance_id,
                    generation=self.generation,
                    timeout_seconds=max(8.0, self.timeout_seconds * 2.0 + 2.0),
                )
                try:
                    worker.start({
                        "protocol": "bacnet-ip",
                        **config,
                        "timeout_ms": self.timeout_ms,
                    })
                except Exception:
                    try:
                        worker.close()
                    except Exception:
                        pass
                    raise
                self._workers[key] = worker
        except Exception:
            self.close()
            raise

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

    def poll_once(self) -> dict:
        rows = []
        if self._closed:
            reason = "BACnet C Worker adapter is closed"
            return self._result([
                self._mark_failure(binding["point_id"], reason) for binding in self.bindings
            ])
        for binding in self.bindings:
            point_id = binding["point_id"]
            key = (str(binding["address"][0]), int(binding["address"][1]),
                   int(binding["device_instance"]))
            try:
                worker = self._workers[key]
                response = worker.read({
                    "host": key[0], "device_instance": key[2],
                    "object_type": int(binding["object_type"]),
                    "object_instance": int(binding["object_instance"]),
                    "property_id": int(binding.get("property_id", 85)),
                    "timeout_ms": self.timeout_ms,
                })
                value = self._decode_typed_value(response.get("typed_value"))
                value = self._apply_scale(value, binding)
                # Status_Flags is not yet read by this C Worker. Never claim GOOD
                # until out_of_service/fault/overridden flags are available.
                sample = self.point_runtime.publish(
                    point_id, value, quality=self._PointQuality.UNCERTAIN,
                    source_driver_id=self.driver_instance_id,
                )
                self._last_errors.pop(point_id, None)
                self._success_count += 1
                rows.append({
                    "point_id": point_id, "ok": True,
                    "value": sample.value, "quality": sample.quality,
                })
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
            "success_count": self._success_count, "failure_count": self._failure_count,
            "last_errors": dict(self._last_errors),
            "workers": {f"{host}:{port}/{device}": worker.diagnostics()
                        for (host, port, device), worker in self._workers.items()},
        }

    def close(self) -> None:
        if self._closed:
            return
        errors = []
        for worker in self._workers.values():
            try:
                worker.close()
            except Exception as exc:
                errors.append(exc)
        self._closed = not errors
        for binding in self.bindings:
            try:
                self.point_runtime.mark_quality(
                    binding["point_id"], self._PointQuality.STALE,
                    source_driver_id=self.driver_instance_id,
                )
            except Exception as exc:
                errors.append(exc)
        if errors:
            raise RuntimeError(
                "BACnet C Worker shutdown/quality transition failed: "
                + "; ".join(f"{type(exc).__name__}: {exc}" for exc in errors)
            )
