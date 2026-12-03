"""Architecture guard: all protocol drivers, including KNX, are C-only."""
from pathlib import Path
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
    ],
)
def test_existing_protocol_builders_reject_python_and_rust_engines(builder, config, message):
    service = DriverManagerService.__new__(DriverManagerService)
    instance = SimpleNamespace(config=config)
    with pytest.raises(ValueError, match=message):
        getattr(service, builder)(None, instance)


def test_mqtt_dev267_prototype_is_not_activated_by_python_driver_manager():
    service = DriverManagerService.__new__(DriverManagerService)
    service._factories = {}
    instance = SimpleNamespace(config={"engine": "c"})
    with pytest.raises(RuntimeError, match="PROTOTYPE / LEGACY INTEGRATION PATH"):
        service._build_mqtt_adapter(None, instance)
    assert "mqtt" not in service._factories


def test_knx_python_path_is_disabled_until_knxnet_ip_c_worker_exists():
    service = DriverManagerService.__new__(DriverManagerService)
    service._factories = {}
    instance = SimpleNamespace(config={"engine": "python"})
    with pytest.raises(RuntimeError, match="KNX C Worker"):
        service._build_knx_adapter(None, instance)
    assert "knxnet-ip" not in service._factories


def test_runtime_catalog_declares_c_only_and_does_not_claim_knx_ready():
    service = DriverManagerService.__new__(DriverManagerService)
    service._factories = {
        "modbus-tcp": object(), "modbus-rtu": object(), "bacnet-ip": object(),
    }
    service._c_worker_command = None
    service._bacnet_c_worker_command = None

    rows = service.catalog()
    engines = {row["driver_id"]: row["supported_engines"] for row in rows}
    assert engines["modbus-tcp"] == ["c"]
    assert engines["modbus-rtu"] == ["c"]
    assert engines["bacnet-ip"] == ["c"]
    assert engines["mqtt"] == ["c"]
    assert engines["knxnet-ip"] == ["c"]
    knx = next(row for row in rows if row["driver_id"] == "knxnet-ip")
    assert knx["runtime_start_supported"] is False
    assert knx["c_engine_available"] is False
    mqtt = next(row for row in rows if row["driver_id"] == "mqtt")
    assert mqtt["runtime_start_supported"] is False
    assert mqtt["c_engine_available"] is False
    assert all(row["rust_engine_available"] is False for row in rows)
    assert all(row["supported_engines"] in ([], ["c"]) for row in rows)


def test_driver_manager_has_no_python_knx_runtime_import_or_factory():
    project_root = Path(__file__).parents[1]
    manager = (project_root / "avic_core/drivers/manager.py").read_text(encoding="utf-8")
    assert "from avic_core.drivers.knx_adapter import" not in manager
    assert "from avic_core.network.knx_tunneling import" not in manager
    assert '"knxnet-ip": self._build_knx_adapter' not in manager


def test_legacy_python_protocol_adapters_and_paho_dependency_are_absent():
    from importlib.util import find_spec

    for module_name in (
        "avic_core.drivers.modbus_tcp_adapter",
        "avic_core.drivers.bacnet_ip_adapter",
        "avic_core.drivers.mqtt_adapter",
        "avic_core.drivers.rust_point_adapter",
        "avic_core.drivers.rust_worker",
        "avic_core.drivers.knx_adapter",
        "avic_core.network.knx_cemi",
        "avic_core.network.knx_tunneling",
        "avic_core.network.knxnet_ip",
        "avic_core.network.modbus_tcp",
    ):
        assert find_spec(module_name) is None, module_name

    project_root = Path(__file__).parents[1]
    pyproject = (project_root / "pyproject.toml").read_text(encoding="utf-8")
    assert "paho-mqtt" not in pyproject
    assert "xknx" not in pyproject
