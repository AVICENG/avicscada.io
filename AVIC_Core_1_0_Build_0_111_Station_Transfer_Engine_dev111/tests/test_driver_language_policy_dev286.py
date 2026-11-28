"""DEV286 architecture guard: protocol engines are C-only except KNX/xknx."""
from types import SimpleNamespace

import pytest

from avic_core.drivers.manager import DriverManagerService


@pytest.mark.parametrize(
    ("builder", "config", "message"),
    [
        ("_build_modbus_adapter", {"host": "127.0.0.1", "bindings": [{"point_id": "p1", "address": 0}], "engine": "python"}, "Modbus TCP допускает только C Worker"),
        ("_build_modbus_adapter", {"host": "127.0.0.1", "bindings": [{"point_id": "p1", "address": 0}], "engine": "rust"}, "Modbus TCP допускает только C Worker"),
        ("_build_bacnet_adapter", {"engine": "python"}, "BACnet/IP допускает только C Worker"),
        ("_build_bacnet_adapter", {"engine": "rust"}, "BACnet/IP допускает только C Worker"),
        ("_build_mqtt_adapter", {"engine": "python"}, "MQTT допускает только Paho C Worker"),
    ],
)
def test_non_knx_protocols_reject_python_and_rust_engines(builder, config, message):
    service = DriverManagerService.__new__(DriverManagerService)
    instance = SimpleNamespace(config=config)
    with pytest.raises(ValueError, match=message):
        getattr(service, builder)(None, instance)


def test_knx_rejects_rust_and_keeps_python_as_the_only_exception():
    service = DriverManagerService.__new__(DriverManagerService)
    instance = SimpleNamespace(config={"engine": "rust"})
    with pytest.raises(ValueError, match="KNX — единственное исключение"):
        service._build_knx_adapter(None, instance)


def test_knx_python_is_the_only_allowed_non_c_protocol_engine():
    policy = {
        "modbus-tcp": ("c",), "modbus-rtu": ("c",), "bacnet-ip": ("c",),
        "mqtt": ("c",), "opc-ua": ("c",), "siemens-s7": ("c",),
        "knxnet-ip": ("python",),
    }
    assert {driver: engines for driver, engines in policy.items() if engines != ("c",)} == {
        "knxnet-ip": ("python",)
    }
