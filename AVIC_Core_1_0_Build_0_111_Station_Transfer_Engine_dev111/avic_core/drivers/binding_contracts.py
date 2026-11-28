"""Protocol-neutral immutable point binding contracts.

These data contracts are shared by native C Worker adapters and the Core
configuration layer. They intentionally contain no protocol client/runtime
implementation and perform no network I/O.
"""
from __future__ import annotations

from dataclasses import dataclass
from math import isfinite
from typing import Literal
import ipaddress

ModbusFunction = Literal[1, 2, 3, 4]


@dataclass(frozen=True, slots=True)
class ModbusTcpPointBinding:
    point_id: str
    function: ModbusFunction
    address: int
    count: int = 1
    data_type: str = "uint16"
    byte_order: Literal["big", "little"] = "big"
    word_order: Literal["big", "little"] = "big"
    scale: float = 1.0
    offset: float = 0.0
    unit_id: int | None = None

    def __post_init__(self) -> None:
        if not self.point_id.strip():
            raise ValueError("point_id is required")
        if self.function not in (1, 2, 3, 4):
            raise ValueError("only Modbus read functions 1..4 are supported")
        if not 0 <= self.address <= 65535:
            raise ValueError("Modbus address must be in range 0..65535")
        if self.unit_id is not None and (isinstance(self.unit_id, bool) or not isinstance(self.unit_id, int) or not 1 <= self.unit_id <= 247):
            raise ValueError("Modbus per-binding Unit ID must be in range 1..247")
        max_count = 2000 if self.function in (1, 2) else 125
        if not 1 <= self.count <= max_count or self.address + self.count > 65536:
            raise ValueError("invalid Modbus address/count")
        sizes = {"uint16": 1, "int16": 1, "uint32": 2, "int32": 2,
                 "float32": 2, "uint64": 4, "int64": 4, "float64": 4}
        if self.function in (1, 2):
            if self.count != 1 or self.data_type not in {"bool", "boolean"}:
                raise ValueError("coil/discrete input bindings require count=1 and bool data type")
        elif self.data_type not in sizes or sizes[self.data_type] != self.count:
            raise ValueError("register count does not match data_type")
        if self.byte_order not in ("big", "little") or self.word_order not in ("big", "little"):
            raise ValueError("invalid byte/word order")
        if not isfinite(float(self.scale)) or not isfinite(float(self.offset)):
            raise ValueError("scale and offset must be finite")


@dataclass(frozen=True, slots=True)
class BacnetIpPointBinding:
    point_id: str
    address: tuple[str, int]
    device_instance: int
    object_type: int
    object_instance: int
    property_id: int = 85
    array_index: int | None = None
    scale: float = 1.0
    offset: float = 0.0

    def __post_init__(self) -> None:
        if not self.point_id.strip():
            raise ValueError("point_id is required")
        if not isinstance(self.address, tuple) or len(self.address) != 2:
            raise ValueError("BACnet address must be (IPv4, UDP port)")
        ipaddress.ip_address(self.address[0])
        if not isinstance(self.address[1], int) or not 1 <= self.address[1] <= 65535:
            raise ValueError("BACnet UDP port must be in range 1..65535")
        if not 0 <= self.device_instance <= 4_194_303:
            raise ValueError("invalid BACnet Device Instance")
        if not 0 <= self.object_type <= 1023 or not 0 <= self.object_instance <= 4_194_303:
            raise ValueError("invalid BACnet object identifier")
        if not 0 <= self.property_id <= 0x3FFFFF:
            raise ValueError("invalid BACnet property identifier")
        if self.array_index is not None and not 0 <= self.array_index <= 0xFFFFFFFF:
            raise ValueError("invalid BACnet array index")
        if not isfinite(float(self.scale)) or not isfinite(float(self.offset)):
            raise ValueError("scale and offset must be finite")


@dataclass(frozen=True, slots=True)
class MqttPointBinding:
    point_id: str
    topic: str
    qos: int = 1
    payload_format: str = "json"
    value_path: str = "value"
    scale: float = 1.0
    offset: float = 0.0

    def __post_init__(self) -> None:
        if not self.point_id.strip() or not self.topic.strip():
            raise ValueError("point_id and topic are required")
        levels = self.topic.split("/")
        if any(("#" in level and level != "#") or ("+" in level and level != "+")
               for level in levels) or ("#" in levels and levels[-1] != "#"):
            raise ValueError("MQTT wildcards must occupy a complete level and # must be final")
        if self.qos not in (0, 1, 2):
            raise ValueError("MQTT QoS must be 0, 1 or 2")
        if self.payload_format not in ("json", "raw"):
            raise ValueError("payload_format must be json or raw")
        if self.payload_format == "json" and not self.value_path.strip():
            raise ValueError("JSON value_path is required")
        if not isfinite(float(self.scale)) or not isfinite(float(self.offset)):
            raise ValueError("scale and offset must be finite")
