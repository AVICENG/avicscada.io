"""Network-scoped BACnet/IP discovery through the native C Worker.

This worker is deliberately independent of configured device workers: first-time
Who-Is discovery must work before any controller has been imported.
"""
from __future__ import annotations

import ipaddress
import socket
from typing import Any, Callable
from uuid import uuid4

from avic_core.drivers.native_worker import NativeDriverWorker
from avic_core.network.identity import DeviceIdentityResolver


class BacnetCWorkerDiscovery:
    """One-shot, bounded, read-only BACnet/IP discovery on one selected NIC."""

    def __init__(
        self,
        *,
        worker_command: list[str] | tuple[str, ...],
        installation_id: str,
        interface_name: str,
        interface_ipv4: str,
        udp_port: int = 47808,
        timeout_seconds: float = 3.0,
        worker_factory: Callable[..., Any] = NativeDriverWorker,
        identity_resolver: DeviceIdentityResolver | None = None,
    ) -> None:
        if not worker_command:
            raise ValueError("BACnet C Worker executable is not registered")
        self.worker_command = tuple(worker_command)
        self.installation_id = str(installation_id).strip()
        self.interface_name = str(interface_name).strip()
        try:
            self.interface_ipv4 = str(ipaddress.IPv4Address(interface_ipv4))
        except ipaddress.AddressValueError as exc:
            raise ValueError("BACnet discovery interface must have a valid IPv4 address") from exc
        if not self.installation_id or not self.interface_name:
            raise ValueError("Installation ID and selected interface are required")
        if isinstance(udp_port, bool) or not isinstance(udp_port, int) or not 1 <= udp_port <= 65535:
            raise ValueError("BACnet UDP port must be between 1 and 65535")
        if isinstance(timeout_seconds, bool) or not isinstance(timeout_seconds, (int, float)) or not 0.1 <= float(timeout_seconds) <= 30.0:
            raise ValueError("BACnet discovery timeout must be between 0.1 and 30 seconds")
        self.udp_port = udp_port
        self.timeout_seconds = float(timeout_seconds)
        self.worker_factory = worker_factory
        self.identity_resolver = identity_resolver or DeviceIdentityResolver()

    @staticmethod
    def _local_udp_port(excluded_port: int) -> int:
        # Reserve an OS-selected port briefly. The C worker binds it immediately
        # after this socket closes, avoiding collisions with the controller's
        # own BACnet/IP port and with other AVIC workers.
        for _ in range(8):
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
                sock.bind(("0.0.0.0", 0))
                candidate = int(sock.getsockname()[1])
            if candidate != excluded_port:
                return candidate
        raise OSError("Unable to reserve a BACnet discovery UDP port distinct from the target port")

    def discover(
        self,
        *,
        low_limit: int | None = None,
        high_limit: int | None = None,
        max_results: int = 512,
    ) -> dict[str, Any]:
        if isinstance(max_results, bool) or not isinstance(max_results, int) or not 1 <= max_results <= 512:
            raise ValueError("BACnet discovery max_results must be between 1 and 512")
        if (low_limit is None) != (high_limit is None):
            raise ValueError("Both BACnet Device Instance range limits must be supplied together")
        if low_limit is not None and (
            isinstance(low_limit, bool) or not isinstance(low_limit, int)
            or isinstance(high_limit, bool) or not isinstance(high_limit, int)
            or not 0 <= low_limit <= high_limit <= 4_194_303
        ):
            raise ValueError("Invalid BACnet Device Instance discovery range")

        # The C worker uses host/port/device_instance as its current device
        # scope. Discovery itself is network-scoped and does not read a device;
        # device_instance=0 is only a valid neutral configuration placeholder.
        worker = self.worker_factory(
            self.worker_command,
            installation_id=self.installation_id,
            project_id=str(uuid4()),
            station_id=str(uuid4()),
            driver_instance_id=str(uuid4()),
            generation=1,
            timeout_seconds=max(8.0, self.timeout_seconds * 2.0 + 2.0),
        )
        config = {
            "protocol": "bacnet-ip",
            "host": self.interface_ipv4,
            "port": self.udp_port,
            "local_port": self._local_udp_port(self.udp_port),
            "device_instance": 0,
            "timeout_ms": max(100, min(30000, int(self.timeout_seconds * 1000))),
            "interface_name": self.interface_name,
            "interface_ipv4": self.interface_ipv4,
        }
        try:
            worker.start(config)
            request: dict[str, Any] = {
                "timeout_ms": config["timeout_ms"],
                "max_results": max_results,
            }
            if low_limit is not None:
                request.update({"low_limit": low_limit, "high_limit": high_limit})
            result = worker.discover(request)
            if not isinstance(result, dict) or not isinstance(result.get("devices"), list):
                raise RuntimeError("BACnet C Worker returned an invalid discovery response")
            devices: list[dict[str, Any]] = []
            for raw in result["devices"]:
                if not isinstance(raw, dict):
                    continue
                item = dict(raw)
                vendor_id = item.get("vendor_id")
                identity = self.identity_resolver.resolve(
                    protocol="bacnet/ip",
                    vendor_id=vendor_id if isinstance(vendor_id, (str, int)) and not isinstance(vendor_id, bool) else None,
                )
                item["identity"] = {
                    "manufacturer": identity.manufacturer,
                    "model": identity.model,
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
                devices.append(item)
            return {
                "protocol": "bacnet-ip",
                "response_count": len(devices),
                "timeout_ms": config["timeout_ms"],
                "devices": devices,
                "interface": {
                    "name": self.interface_name,
                    "ipv4": self.interface_ipv4,
                    "udp_port": self.udp_port,
                },
            }
        finally:
            worker.close()
