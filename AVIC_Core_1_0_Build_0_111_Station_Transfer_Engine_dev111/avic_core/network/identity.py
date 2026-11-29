"""Cross-protocol device identity with explicit evidence and confidence.

The resolver never guesses a model. Protocol identifiers and device-reported
properties are kept distinct from MAC OUI evidence, which may identify only a
network interface vendor rather than the device OEM.
"""
from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
from typing import Iterable


class IdentityConfidence(str, Enum):
    CONFIRMED = "confirmed"
    INFERRED = "inferred"
    UNKNOWN = "unknown"


@dataclass(frozen=True)
class IdentityEvidence:
    field: str
    value: str
    source: str
    confidence: IdentityConfidence = IdentityConfidence.CONFIRMED
    protocol: str | None = None


@dataclass(frozen=True)
class DeviceIdentity:
    manufacturer: str | None = None
    model: str | None = None
    device_type: str | None = None
    firmware_revision: str | None = None
    manufacturer_source: str | None = None
    model_source: str | None = None
    confidence: IdentityConfidence = IdentityConfidence.UNKNOWN
    evidence: tuple[IdentityEvidence, ...] = ()
    manufacturer_confidence: IdentityConfidence = IdentityConfidence.UNKNOWN
    model_confidence: IdentityConfidence = IdentityConfidence.UNKNOWN
    product_code: str | None = None
    product_code_source: str | None = None
    product_code_confidence: IdentityConfidence = IdentityConfidence.UNKNOWN

    def to_dict(self) -> dict[str, object]:
        """Return a JSON-safe identity snapshot with provenance per field."""
        return {
            "manufacturer": self.manufacturer,
            "model": self.model,
            "device_type": self.device_type,
            "firmware_revision": self.firmware_revision,
            "manufacturer_source": self.manufacturer_source,
            "model_source": self.model_source,
            "confidence": self.confidence.value,
            "manufacturer_confidence": self.manufacturer_confidence.value,
            "model_confidence": self.model_confidence.value,
            "product_code": self.product_code,
            "product_code_source": self.product_code_source,
            "product_code_confidence": self.product_code_confidence.value,
            "evidence": [
                {
                    "field": item.field,
                    "value": item.value,
                    "source": item.source,
                    "confidence": item.confidence.value,
                    "protocol": item.protocol,
                }
                for item in self.evidence
            ],
        }


@dataclass(frozen=True)
class VendorRecord:
    name: str
    protocol: str
    identifier: str


@dataclass(frozen=True)
class OuiRecord:
    name: str
    prefix: str
    source: str = "oui-registry"


class VendorRegistry:
    """Protocol-scoped vendor ID registry; may be extended by signed packs."""

    def __init__(self, records: Iterable[VendorRecord] | None = None):
        self._records: dict[tuple[str, str], VendorRecord] = {}
        defaults = (VendorRecord("Trend Control Systems", "bacnet", "91"),)
        for record in defaults if records is None else records:
            self.register(record)

    def register(self, record: VendorRecord) -> None:
        protocol = record.protocol.strip().lower()
        identifier = record.identifier.strip().lower()
        name = record.name.strip()
        if not protocol or not identifier or not name:
            raise ValueError("vendor record fields must be non-empty")
        key = (protocol, identifier)
        normalized = VendorRecord(name, protocol, identifier)
        existing = self._records.get(key)
        if existing is not None and existing != normalized:
            raise ValueError(f"conflicting vendor record for {protocol}:{identifier}")
        self._records[key] = normalized

    def resolve(self, protocol: str, identifier: str | int | None) -> VendorRecord | None:
        if identifier is None:
            return None
        key = (protocol.strip().lower(), str(identifier).strip().lower())
        return self._records.get(key)


class OuiRegistry:
    """Explicit MAC-prefix registry. No vendor names are synthesized or guessed."""

    _VALID_PREFIX_LENGTHS = frozenset({6, 7, 9})

    def __init__(self, records: Iterable[OuiRecord] | None = None):
        self._records: dict[str, OuiRecord] = {}
        for record in records or ():
            self.register(record)

    def register(self, record: OuiRecord) -> None:
        prefix = _normalize_hex(record.prefix)
        name = record.name.strip()
        source = record.source.strip()
        if len(prefix) not in self._VALID_PREFIX_LENGTHS or not name or not source:
            raise ValueError("OUI record requires a valid 24/28/36-bit prefix, name and source")
        normalized = OuiRecord(name, prefix, source)
        existing = self._records.get(prefix)
        if existing is not None and existing != normalized:
            raise ValueError(f"conflicting OUI record for prefix {prefix}")
        self._records[prefix] = normalized

    def resolve(self, mac_address: str | None) -> OuiRecord | None:
        normalized = _normalize_mac(mac_address)
        if normalized is None or not _is_globally_administered_unicast_mac(normalized):
            # Locally administered and multicast/group MACs do not carry a
            # globally assigned IEEE OUI that can safely identify a vendor.
            return None
        for size in (9, 7, 6):
            record = self._records.get(normalized[:size])
            if record is not None:
                return record
        return None


class DeviceIdentityResolver:
    """Resolve identity using protocol IDs, device properties and OUI evidence."""

    def __init__(
        self,
        registry: VendorRegistry | None = None,
        oui_registry: OuiRegistry | None = None,
    ):
        self.registry = registry if registry is not None else VendorRegistry()
        self.oui_registry = oui_registry if oui_registry is not None else OuiRegistry()

    def resolve(
        self,
        *,
        protocol: str,
        vendor_id: str | int | None = None,
        vendor_name: str | None = None,
        model_name: str | None = None,
        product_code: str | None = None,
        device_type: str | None = None,
        firmware_revision: str | None = None,
        mac_address: str | None = None,
    ) -> DeviceIdentity:
        p = protocol.strip().lower()
        protocol_aliases = {
            "bacnet/ip": "bacnet",
            "bacnet-ip": "bacnet",
            "modbus/tcp": "modbus",
            "modbus-tcp": "modbus",
            "modbus/rtu": "modbus",
            "modbus-rtu": "modbus",
        }
        protocol_key = protocol_aliases.get(p, p)
        evidence: list[IdentityEvidence] = []
        manufacturer = None
        manufacturer_source = None
        manufacturer_confidence = IdentityConfidence.UNKNOWN

        reported_vendor = vendor_name.strip() if vendor_name and vendor_name.strip() else None
        vendor_record = self.registry.resolve(protocol_key, vendor_id)
        if reported_vendor:
            manufacturer = reported_vendor
            manufacturer_source = f"{p}.vendor_name"
            manufacturer_confidence = IdentityConfidence.CONFIRMED
            evidence.append(IdentityEvidence(
                "manufacturer", manufacturer, manufacturer_source,
                IdentityConfidence.CONFIRMED, p,
            ))
            if vendor_record is not None:
                evidence.append(IdentityEvidence(
                    "protocol_vendor_id", vendor_record.name,
                    f"{p}.vendor_id:{vendor_id}", IdentityConfidence.CONFIRMED, p,
                ))
        elif vendor_record is not None:
            manufacturer = vendor_record.name
            manufacturer_source = f"{p}.vendor_id:{vendor_id}"
            manufacturer_confidence = IdentityConfidence.CONFIRMED
            evidence.append(IdentityEvidence(
                "manufacturer", manufacturer, manufacturer_source,
                IdentityConfidence.CONFIRMED, p,
            ))

        model = model_name.strip() if model_name and model_name.strip() else None
        model_source = f"{p}.model_name" if model else None
        model_confidence = IdentityConfidence.CONFIRMED if model else IdentityConfidence.UNKNOWN
        if model:
            evidence.append(IdentityEvidence(
                "model", model, model_source or "", IdentityConfidence.CONFIRMED, p,
            ))

        code = product_code.strip() if product_code and product_code.strip() else None
        product_code_source = f"{p}.product_code" if code else None
        product_code_confidence = IdentityConfidence.CONFIRMED if code else IdentityConfidence.UNKNOWN
        if code:
            evidence.append(IdentityEvidence(
                "product_code", code, product_code_source or "",
                IdentityConfidence.CONFIRMED, p,
            ))

        dtype = device_type.strip() if device_type and device_type.strip() else None
        if dtype:
            evidence.append(IdentityEvidence(
                "device_type", dtype, f"{p}.device_type", IdentityConfidence.CONFIRMED, p,
            ))

        firmware = firmware_revision.strip() if firmware_revision and firmware_revision.strip() else None
        if firmware:
            evidence.append(IdentityEvidence(
                "firmware_revision", firmware, f"{p}.firmware_revision",
                IdentityConfidence.CONFIRMED, p,
            ))

        normalized_mac = _format_mac(mac_address)
        oui_record = self.oui_registry.resolve(mac_address)
        if normalized_mac:
            evidence.append(IdentityEvidence(
                "mac_address", normalized_mac, "network.mac_address",
                IdentityConfidence.CONFIRMED, p,
            ))
        if oui_record is not None:
            # IEEE OUI identifies the network-interface vendor, not the
            # controller/device OEM. Never promote it into manufacturer.
            oui_source = f"{oui_record.source}:{oui_record.prefix}"
            evidence.append(IdentityEvidence(
                "network_interface_vendor", oui_record.name, oui_source,
                IdentityConfidence.INFERRED, p,
            ))

        confidence = IdentityConfidence.UNKNOWN
        if (
            manufacturer_confidence == IdentityConfidence.CONFIRMED
            or model_confidence == IdentityConfidence.CONFIRMED
            or product_code_confidence == IdentityConfidence.CONFIRMED
            or dtype
            or firmware
        ):
            confidence = IdentityConfidence.CONFIRMED
        elif manufacturer_confidence == IdentityConfidence.INFERRED:
            confidence = IdentityConfidence.INFERRED

        return DeviceIdentity(
            manufacturer=manufacturer,
            model=model,
            device_type=dtype,
            firmware_revision=firmware,
            manufacturer_source=manufacturer_source,
            model_source=model_source,
            confidence=confidence,
            evidence=tuple(evidence),
            manufacturer_confidence=manufacturer_confidence,
            model_confidence=model_confidence,
            product_code=code,
            product_code_source=product_code_source,
            product_code_confidence=product_code_confidence,
        )


def _normalize_hex(value: str) -> str:
    if not isinstance(value, str):
        return ""
    compact = value.strip().replace(":", "").replace("-", "").replace(".", "")
    if not compact or any(char not in "0123456789abcdefABCDEF" for char in compact):
        return ""
    return compact.lower()


def _normalize_mac(value: str | None) -> str | None:
    if not isinstance(value, str):
        return None
    normalized = _normalize_hex(value)
    return normalized if len(normalized) == 12 else None



def _is_globally_administered_unicast_mac(normalized: str) -> bool:
    """Only globally administered unicast MACs are eligible for OUI lookup."""
    first_octet = int(normalized[:2], 16)
    return (first_octet & 0x03) == 0

def _format_mac(value: str | None) -> str | None:
    normalized = _normalize_mac(value)
    if normalized is None:
        return None
    return ":".join(normalized[index:index + 2] for index in range(0, 12, 2))
