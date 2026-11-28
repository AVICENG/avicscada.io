from __future__ import annotations

import pytest

from avic_core.drivers.binding_contracts import (
    BacnetIpPointBinding,
    ModbusTcpPointBinding,
    MqttPointBinding,
)
from avic_core.drivers.value_conversion import decode_registers


def test_native_worker_binding_contracts_are_protocol_neutral():
    modbus = ModbusTcpPointBinding("p-temp", 3, 10, data_type="uint16", scale=0.1)
    bacnet = BacnetIpPointBinding("p-bacnet", ("192.0.2.10", 47808), 1234, 0, 1)
    mqtt = MqttPointBinding("p-mqtt", "plant/ahu/temperature", qos=1)

    assert modbus.point_id == "p-temp"
    assert bacnet.address == ("192.0.2.10", 47808)
    assert mqtt.topic == "plant/ahu/temperature"


@pytest.mark.parametrize(
    "factory",
    [
        lambda: ModbusTcpPointBinding("p", 5, 0),
        lambda: ModbusTcpPointBinding("p", 3, 0, unit_id=248),
        lambda: BacnetIpPointBinding("p", ("not-an-ip", 47808), 1, 0, 1),
        lambda: MqttPointBinding("p", "plant/ahu#"),
    ],
)
def test_native_binding_contracts_reject_invalid_configuration(factory):
    with pytest.raises(ValueError):
        factory()


def test_value_conversion_is_available_without_modbus_transport_client():
    assert decode_registers([0xFFFE], "int16") == -2
    assert decode_registers([0x3F80, 0x0000], "float32") == 1.0


def test_driver_manager_uses_neutral_binding_contracts():
    from avic_core.drivers import manager

    assert manager.ModbusTcpPointBinding is ModbusTcpPointBinding
    assert manager.BacnetIpPointBinding is BacnetIpPointBinding
    assert manager.MqttPointBinding is MqttPointBinding


def test_driver_package_does_not_export_legacy_python_protocol_adapters():
    import avic_core.drivers as drivers

    assert not hasattr(drivers, "ModbusTcpPointAdapter")
    assert not hasattr(drivers, "BacnetIpPointAdapter")
    assert not hasattr(drivers, "MqttPointAdapter")
    assert drivers.NativeWorkerPointAdapter.__name__ == "NativeWorkerPointAdapter"
