"""Bounded read-only BACnet device inspection through the native C Worker."""
from __future__ import annotations

import ipaddress
import socket
import time
from typing import Any, Callable
from uuid import uuid4

from avic_core.drivers.native_worker import NativeDriverWorker
from avic_core.drivers.bacnet_c_worker_adapter import BacnetCWorkerPointAdapter


DEVICE_PROPERTIES = {
    "object_name": 77,
    "vendor_id": 120,
    "vendor_name": 121,
    "model_name": 70,
    "firmware_revision": 44,
}
POINT_PROPERTIES = {
    "object_name": 77,
    "description": 28,
    "present_value": 85,
    "units": 117,
    "status_flags": 111,
    "reliability": 103,
    "out_of_service": 81,
}
SCHEDULE_PROPERTIES = {
    "object_name": 77,
    "description": 28,
    "present_value": 85,
    "weekly_schedule": 123,
    "exception_schedule": 38,
    "effective_period": 32,
}

def _reliability_is_no_fault(value: Any) -> bool:
    """Accept only BACnet Reliability enum 0 or its explicit decoded label."""
    return (type(value) is int and value == 0) or value == "no-fault-detected"

def _reliability_is_faulted(value: Any) -> bool:
    """Recognize standard BACnet Reliability fault enumerations (1..23)."""
    return type(value) is int and 1 <= value <= 23



class BacnetCWorkerInspector:
    """One-shot unicast inspector. It has no BACnet write operation."""

    def __init__(
        self, *, worker_command: list[str] | tuple[str, ...],
        installation_id: str, interface_name: str, interface_ipv4: str,
        target_ipv4: str, udp_port: int, device_instance: int,
        timeout_seconds: float = 2.0, max_objects: int = 512,
        worker_factory: Callable[..., Any] = NativeDriverWorker,
        request_interval_seconds: float = 0.5,
        operation_timeout_seconds: float = 120.0,
    ) -> None:
        if not worker_command:
            raise ValueError("BACnet C Worker executable is not registered")
        try:
            self.interface_ipv4 = str(ipaddress.IPv4Address(interface_ipv4))
            self.target_ipv4 = str(ipaddress.IPv4Address(target_ipv4))
        except ipaddress.AddressValueError as exc:
            raise ValueError("BACnet inspection requires valid IPv4 addresses") from exc
        if not interface_name or not installation_id:
            raise ValueError("Installation and network interface are required")
        if isinstance(udp_port, bool) or not isinstance(udp_port, int) or not 1 <= udp_port <= 65535:
            raise ValueError("BACnet UDP port must be between 1 and 65535")
        if isinstance(device_instance, bool) or not isinstance(device_instance, int) or not 0 <= device_instance <= 4_194_303:
            raise ValueError("Invalid BACnet Device Instance")
        if isinstance(timeout_seconds, bool) or not isinstance(timeout_seconds, (int, float)) or not 0.2 <= float(timeout_seconds) <= 5.0:
            raise ValueError("BACnet inspection timeout must be between 0.2 and 5 seconds")
        if isinstance(max_objects, bool) or not isinstance(max_objects, int) or not 1 <= max_objects <= 4096:
            raise ValueError("max_objects must be between 1 and 4096")
        if isinstance(request_interval_seconds, bool) or not isinstance(request_interval_seconds, (int, float)) or not 0.0 <= float(request_interval_seconds) <= 5.0:
            raise ValueError("request interval must be between 0 and 5 seconds")
        if isinstance(operation_timeout_seconds, bool) or not isinstance(operation_timeout_seconds, (int, float)) or not 0.1 <= float(operation_timeout_seconds) <= 900.0:
            raise ValueError("operation timeout must be between 0.1 and 900 seconds")
        self.command = tuple(worker_command)
        self.installation_id = installation_id
        self.interface_name = interface_name
        self.udp_port = udp_port
        self.device_instance = device_instance
        self.timeout_ms = int(float(timeout_seconds) * 1000)
        self.max_objects = max_objects
        self.worker_factory = worker_factory
        self.request_interval_seconds = float(request_interval_seconds)
        self.operation_timeout_seconds = float(operation_timeout_seconds)

    @staticmethod
    def _local_udp_port(excluded_port: int) -> int:
        for _ in range(8):
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
                sock.bind(("0.0.0.0", 0))
                candidate = int(sock.getsockname()[1])
            if candidate != excluded_port:
                return candidate
        raise OSError("Unable to reserve a BACnet inspection UDP port")

    def read_points(self, bindings: list[dict[str, Any]]) -> list[dict[str, Any]]:
        """Read up to 40 explicit point bindings through one C worker; never write."""
        if not isinstance(bindings, list) or not 1 <= len(bindings) <= 40:
            raise ValueError("BACnet point read requires 1..40 bindings")
        normalized = []
        seen = set()
        for item in bindings:
            if not isinstance(item, dict):
                raise ValueError("BACnet point binding must be an object")
            point_id = str(item.get("point_id", "")).strip()
            object_type, instance = item.get("object_type"), item.get("object_instance")
            if not point_id or point_id in seen:
                raise ValueError("BACnet point bindings require unique point IDs")
            if (isinstance(object_type, bool) or not isinstance(object_type, int)
                or not 0 <= object_type < 1024 or isinstance(instance, bool)
                or not isinstance(instance, int) or not 0 <= instance <= 4_194_303):
                raise ValueError(f"Invalid BACnet object binding for point {point_id}")
            seen.add(point_id)
            normalized.append((point_id, object_type, instance, str(item.get("unit", ""))))

        worker = self.worker_factory(
            self.command, installation_id=self.installation_id,
            project_id=str(uuid4()), station_id=str(uuid4()),
            driver_instance_id=str(uuid4()), generation=1,
            timeout_seconds=max(1.0, self.timeout_ms / 1000.0 + 1.0),
        )
        config = {
            "protocol": "bacnet-ip", "host": self.target_ipv4,
            "port": self.udp_port, "local_port": self._local_udp_port(self.udp_port),
            "device_instance": self.device_instance, "timeout_ms": self.timeout_ms,
            "interface_name": self.interface_name, "interface_ipv4": self.interface_ipv4,
        }
        deadline = time.monotonic() + self.operation_timeout_seconds
        deadline_exceeded = False
        last_request = 0.0

        def read(object_type: int, instance: int, property_id: int) -> Any:
            nonlocal last_request, deadline_exceeded
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                deadline_exceeded = True
                raise TimeoutError("BACnet point read operation deadline exceeded")
            delay = self.request_interval_seconds - (time.monotonic() - last_request)
            if last_request and delay > 0:
                if delay >= remaining:
                    deadline_exceeded = True
                    raise TimeoutError("BACnet point read operation deadline exceeded")
                time.sleep(delay)
            if time.monotonic() >= deadline:
                deadline_exceeded = True
                raise TimeoutError("BACnet point read operation deadline exceeded")
            try:
                response = worker.read({
                    "host": self.target_ipv4, "device_instance": self.device_instance,
                    "object_type": object_type, "object_instance": instance,
                    "property_id": property_id, "timeout_ms": self.timeout_ms,
                })
            finally:
                last_request = time.monotonic()
            if time.monotonic() >= deadline:
                deadline_exceeded = True
                raise TimeoutError("BACnet point read operation deadline exceeded")
            typed = response.get("typed_value") if isinstance(response, dict) else None
            if not isinstance(typed, dict) or "value_type" not in typed:
                raise RuntimeError("BACnet C Worker returned malformed typed value")
            return BacnetCWorkerPointAdapter._decode_typed_value(typed)

        try:
            worker.start(config)
            results = []
            for point_index, (point_id, object_type, instance, fallback_unit) in enumerate(normalized):
                try:
                    value = read(object_type, instance, 85)
                    try:
                        unit_code = read(object_type, instance, 117)
                        unit = {62: "°C", 64: "°F", 98: "%"}.get(unit_code, fallback_unit)
                    except Exception:
                        unit = fallback_unit
                    try:
                        flags = read(object_type, instance, 111)
                    except Exception:
                        flags = None
                    try:
                        reliability = read(object_type, instance, 103)
                    except Exception:
                        reliability = None
                    if value is None:
                        quality = "UNCERTAIN"
                    elif not isinstance(flags, list) or len(flags) != 4 or any(
                        not isinstance(flag, bool) for flag in flags
                    ):
                        quality = "UNCERTAIN"
                    elif flags[3]:
                        quality = "DISABLED"
                    elif flags[1]:
                        quality = "BAD_COMMUNICATION"
                    elif flags[2]:
                        quality = "UNCERTAIN"
                    elif not _reliability_is_no_fault(reliability):
                        # Missing/unsupported or non-zero Reliability must
                        # never be promoted to GOOD by a clean Status_Flags.
                        quality = "UNCERTAIN"
                    else:
                        quality = "GOOD"
                    results.append({
                        "point_id": point_id, "ok": True, "value": value,
                        "unit": unit, "quality": quality,
                    })
                    if deadline_exceeded:
                        for remaining_point_id, *_ in normalized[point_index + 1:]:
                            results.append({
                                "point_id": remaining_point_id, "ok": False,
                                "quality": "COMM_LOST",
                                "error": "TimeoutError: BACnet point read operation deadline exceeded",
                            })
                        break
                except Exception as exc:
                    results.append({
                        "point_id": point_id, "ok": False, "quality": "COMM_LOST",
                        "error": f"{type(exc).__name__}: {exc}"[:512],
                    })
                    if isinstance(exc, TimeoutError):
                        for remaining_point_id, *_ in normalized[point_index + 1:]:
                            results.append({
                                "point_id": remaining_point_id, "ok": False,
                                "quality": "COMM_LOST",
                                "error": "TimeoutError: BACnet point read operation deadline exceeded",
                            })
                        break
            return results
        finally:
            worker.close()

    def inspect(self) -> dict[str, Any]:
        worker = self.worker_factory(
            self.command, installation_id=self.installation_id,
            project_id=str(uuid4()), station_id=str(uuid4()),
            driver_instance_id=str(uuid4()), generation=1,
            timeout_seconds=max(1.0, self.timeout_ms / 1000.0 + 1.0),
        )
        config = {
            "protocol": "bacnet-ip", "host": self.target_ipv4,
            "port": self.udp_port, "local_port": self._local_udp_port(self.udp_port),
            "device_instance": self.device_instance, "timeout_ms": self.timeout_ms,
            "interface_name": self.interface_name,
            "interface_ipv4": self.interface_ipv4,
        }
        deadline = time.monotonic() + self.operation_timeout_seconds
        last_request = 0.0

        def read(object_type: int, object_instance: int, property_id: int,
                 array_index: int | None = None) -> Any:
            nonlocal last_request
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("BACnet inspection operation deadline exceeded")
            delay = self.request_interval_seconds - (time.monotonic() - last_request)
            if last_request and delay > 0:
                if delay >= remaining:
                    raise TimeoutError("BACnet inspection operation deadline exceeded")
                time.sleep(delay)
            if time.monotonic() >= deadline:
                raise TimeoutError("BACnet inspection operation deadline exceeded")
            request = {
                "host": self.target_ipv4, "device_instance": self.device_instance,
                "object_type": object_type, "object_instance": object_instance,
                "property_id": property_id, "timeout_ms": self.timeout_ms,
            }
            if array_index is not None:
                request["array_index"] = array_index
            try:
                response = worker.read(request)
            finally:
                last_request = time.monotonic()
            if time.monotonic() >= deadline:
                raise TimeoutError("BACnet inspection operation deadline exceeded")
            typed = response.get("typed_value") if isinstance(response, dict) else None
            if not isinstance(typed, dict) or "value_type" not in typed:
                raise RuntimeError("BACnet C Worker returned malformed typed value")
            return typed.get("value")

        try:
            worker.start(config)
            identity: dict[str, Any] = {"device_instance": self.device_instance}
            identity_errors: dict[str, str] = {}
            for name, property_id in DEVICE_PROPERTIES.items():
                try:
                    identity[name] = read(8, self.device_instance, property_id)
                except Exception as exc:
                    identity[name] = None
                    identity_errors[name] = f"{type(exc).__name__}: {exc}"[:512]
                    if isinstance(exc, TimeoutError):
                        break
            if identity_errors:
                identity["property_errors"] = identity_errors

            if time.monotonic() >= deadline:
                return {
                    "device_identity": identity, "objects": [],
                    "point_snapshots": [], "warnings": ["Inspection deadline exceeded during device identity read"],
                    "object_count": 0, "read_only": True,
                    "complete": False, "timed_out": True,
                }

            try:
                count = read(8, self.device_instance, 76, 0)
            except TimeoutError as exc:
                return {
                    "device_identity": identity, "objects": [],
                    "point_snapshots": [], "warnings": [str(exc)],
                    "object_count": 0, "read_only": True,
                    "complete": False, "timed_out": True,
                }
            if isinstance(count, bool) or not isinstance(count, int) or not 0 <= count <= self.max_objects:
                raise ValueError(
                    f"Invalid or excessive BACnet Object_List count: {count!r}; limit={self.max_objects}"
                )

            objects: list[dict[str, Any]] = []
            snapshots: list[dict[str, Any]] = []
            warnings: list[str] = []
            timed_out = False
            for index in range(1, count + 1):
                if time.monotonic() >= deadline:
                    warnings.append("Inspection deadline exceeded while reading Object_List")
                    timed_out = True
                    break
                try:
                    oid = read(8, self.device_instance, 76, index)
                    if not isinstance(oid, dict):
                        raise ValueError("Object_List item is not an ObjectIdentifier")
                    object_type = oid.get("object_type")
                    instance = oid.get("object_instance")
                    if (isinstance(object_type, bool) or not isinstance(object_type, int)
                        or not 0 <= object_type < 1024
                        or isinstance(instance, bool) or not isinstance(instance, int)
                        or not 0 <= instance <= 4_194_303):
                        raise ValueError("Object_List item contains an invalid ObjectIdentifier")
                except Exception as exc:
                    if isinstance(exc, TimeoutError):
                        warnings.append(str(exc))
                        timed_out = True
                        break
                    raise ValueError(f"Invalid Object_List item at index {index}: {exc}") from exc

                type_name = {
                    0: "analog-input", 1: "analog-output", 2: "analog-value",
                    3: "binary-input", 4: "binary-output", 5: "binary-value",
                    8: "device", 13: "multi-state-input", 14: "multi-state-output",
                    17: "schedule", 19: "trend-log",
                }.get(object_type, f"unknown-{object_type}")
                native_id = f"bacnet:object:{object_type}:{instance}"
                object_name = None
                try:
                    object_name = read(object_type, instance, 77)
                except Exception as exc:
                    warnings.append(f"{native_id}: Object_Name unavailable: {exc}")
                    if isinstance(exc, TimeoutError):
                        timed_out = True
                objects.append({
                    "object_type": object_type, "type_name": type_name,
                    "instance": instance, "native_identity": native_id,
                    "object_name": object_name,
                })

                if timed_out:
                    break
                property_map = SCHEDULE_PROPERTIES if object_type == 17 else POINT_PROPERTIES
                if object_type not in (0, 1, 2, 3, 4, 5, 17):
                    continue
                properties: dict[str, dict[str, Any]] = {}
                for name, property_id in property_map.items():
                    try:
                        value = object_name if name == "object_name" else read(object_type, instance, property_id)
                        properties[name] = {"value": value, "error": None}
                    except Exception as exc:
                        properties[name] = {"value": None, "error": f"{type(exc).__name__}: {exc}"[:512]}
                        if isinstance(exc, TimeoutError):
                            timed_out = True
                            break
                pv = properties.get("present_value", {})
                reliability = properties.get("reliability", {})
                flags = properties.get("status_flags", {})
                quality = "unknown"
                if pv.get("error") is None and "present_value" in properties:
                    flag_values = flags.get("value")
                    if reliability.get("error") is not None or flags.get("error") is not None:
                        quality = "uncertain"
                    elif not isinstance(flag_values, list) or len(flag_values) != 4 or any(
                        not isinstance(flag, bool) for flag in flag_values
                    ):
                        quality = "uncertain"
                    elif flag_values[3]:
                        quality = "disabled"
                    elif flag_values[1]:
                        quality = "bad_communication"
                    elif flag_values[2]:
                        quality = "uncertain"
                    elif _reliability_is_faulted(reliability.get("value")):
                        quality = "unreliable"
                    elif not _reliability_is_no_fault(reliability.get("value")):
                        # Missing, malformed, unsupported or unknown enum values
                        # remain uncertain; only standard fault enums are unreliable.
                        quality = "uncertain"
                    else:
                        # IN_ALARM is an alarm state, not a data-quality fault.
                        quality = "good"
                snapshots.append({
                    "object_type": type_name, "instance": instance,
                    "native_identity": native_id, "quality": quality,
                    "properties": properties,
                })
                if timed_out:
                    warnings.append("Inspection deadline exceeded; returning a partial read-only snapshot")
                    break
            return {
                "device_identity": identity, "objects": objects,
                "point_snapshots": snapshots, "warnings": warnings,
                "object_count": len(objects), "read_only": True,
                "complete": not timed_out, "timed_out": timed_out,
            }
        finally:
            worker.close()
