"""Protocol-neutral value conversion helpers used after native worker reads."""
from __future__ import annotations

import struct
from typing import Literal


_BYTE_ORDERS = ("big", "little")


def decode_registers(
    registers: list[int] | tuple[int, ...],
    data_type: str = "uint16",
    *,
    byte_order: Literal["big", "little"] = "big",
    word_order: Literal["big", "little"] = "big",
):
    """Decode validated 16-bit Modbus registers without performing I/O."""
    if byte_order not in _BYTE_ORDERS or word_order not in _BYTE_ORDERS:
        raise ValueError("byte_order and word_order must be big or little")
    if not registers or any(not isinstance(x, int) or not 0 <= x <= 65535 for x in registers):
        raise ValueError("registers must contain 16-bit unsigned integers")
    sizes = {"uint16": 1, "int16": 1, "uint32": 2, "int32": 2, "float32": 2,
             "uint64": 4, "int64": 4, "float64": 4}
    if data_type not in sizes or len(registers) != sizes[data_type]:
        raise ValueError("register count does not match supported data_type")
    words = list(registers)
    if word_order == "little" and len(words) > 1:
        words.reverse()
    raw = b"".join(x.to_bytes(2, "big") for x in words)
    if byte_order == "little":
        raw = b"".join(raw[i:i + 2][::-1] for i in range(0, len(raw), 2))
    fmt = {"uint16": ">H", "int16": ">h", "uint32": ">I", "int32": ">i",
           "float32": ">f", "uint64": ">Q", "int64": ">q", "float64": ">d"}[data_type]
    return struct.unpack(fmt, raw)[0]
