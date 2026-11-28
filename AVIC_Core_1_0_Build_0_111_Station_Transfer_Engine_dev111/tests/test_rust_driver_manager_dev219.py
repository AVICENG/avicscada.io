from __future__ import annotations

from pathlib import Path

from avic_core.application import CoreApplication
from avic_core.domain.models import Platform, Project, Station
from avic_core.drivers import manager as manager_module
from avic_core.drivers.manager import DriverInstance


def test_driver_manager_rejects_legacy_rust_engine_for_modbus(tmp_path):
    import pytest
    executable = tmp_path / ("avic-driver-worker.exe" if __import__("os").name == "nt" else "avic-driver-worker")
    executable.write_bytes(b"test placeholder")
    if __import__("os").name != "nt":
        executable.chmod(0o755)

    with CoreApplication(tmp_path / "data", rust_worker_command=executable) as core:
        platform = Platform(name="AVIC Platform")
        project = Project(name="Project A", platform_id=platform.id)
        station = Station(name="Station A", project_id=project.id)
        core.repository.save(platform)
        core.repository.save(project)
        core.repository.save(station)
        instance = DriverInstance(
            name="Legacy Modbus Rust", station_id=station.id,
            driver_id="modbus-tcp", protocol="Modbus TCP",
            config={
                "engine": "rust", "host": "192.0.2.10", "port": 502,
                "unit_id": 1, "timeout": 2.0,
                "bindings": [{
                    "point_id": "point-1", "function": 3,
                    "address": 0, "count": 1, "data_type": "uint16",
                }],
            },
        )
        with pytest.raises(ValueError, match="requires the libmodbus C Worker"):
            core.driver_manager._build_modbus_adapter(core, instance)


def test_rust_worker_path_must_be_absolute_and_exist(tmp_path):
    with CoreApplication(tmp_path / "data") as core:
        import pytest
        with pytest.raises(ValueError, match="absolute"):
            core.driver_manager.register_rust_worker_command("avic-driver-worker")
