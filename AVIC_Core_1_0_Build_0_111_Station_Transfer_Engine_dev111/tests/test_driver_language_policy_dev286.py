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
        ("_build_mqtt_adapter", {"engine": "rust"}, "MQTT допускает только Paho C Worker"),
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


def test_runtime_catalog_exposes_only_c_except_knx_python():
    service = DriverManagerService.__new__(DriverManagerService)
    service._factories = {
        "modbus-tcp": object(), "modbus-rtu": object(), "bacnet-ip": object(),
        "knxnet-ip": object(), "mqtt": object(),
    }
    service._c_worker_command = None
    service._bacnet_c_worker_command = None
    service._mqtt_c_worker_command = None

    rows = service.catalog()
    engines = {row["driver_id"]: row["supported_engines"] for row in rows}
    assert engines["modbus-tcp"] == ["c"]
    assert engines["modbus-rtu"] == ["c"]
    assert engines["bacnet-ip"] == ["c"]
    assert engines["mqtt"] == ["c"]
    assert engines["knxnet-ip"] == ["python"]
    assert all(row["rust_engine_available"] is False for row in rows)
    assert all(
        row["supported_engines"] in ([], ["c"], ["python"])
        for row in rows
    )
