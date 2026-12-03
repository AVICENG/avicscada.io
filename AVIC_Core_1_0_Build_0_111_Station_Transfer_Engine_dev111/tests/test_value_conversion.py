import pytest

from avic_core.drivers.value_conversion import decode_registers


def test_decode_registers_supports_signed_float_and_word_order():
    assert decode_registers([0xFFFE], "int16") == -2
    assert decode_registers([0x3F80, 0x0000], "float32") == 1.0
    assert decode_registers([0x0000, 0x3F80], "float32", word_order="little") == 1.0


def test_decode_rejects_wrong_register_count_and_order():
    with pytest.raises(ValueError):
        decode_registers([1], "float32")
    with pytest.raises(ValueError):
        decode_registers([1], "uint16", byte_order="middle")
