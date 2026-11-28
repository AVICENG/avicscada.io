from __future__ import annotations

import os
from pathlib import Path

import pytest

from avic_core.application import CoreApplication
from avic_core.domain.models import Platform, Project, Station
from avic_core.drivers import manager as manager_module
from avic_core.drivers.manager import DriverInstance


def _bacnet_instance(station_id: str) -> DriverInstance:
    return DriverInstance(
        name="BACnet C", station_id=station_id, driver_id="bacnet-ip",
        protocol="BACnet/IP",
        config={
            "engine": "c",
            "network_id": "plant-lan", "interface_name": "loopback",
            "local_address": "127.0.0.1", "subnet_cidr": "127.0.0.0/8",
            "udp_port": 47808, "timeout": 2.0,
            "bindings": [{
                "point_id": "point-1", "address": ["192.0.2.40", 47808],
                "device_instance": 1234, "object_type": 0,
                "object_instance": 1, "property_id": 85,
            }],
        },
    )


def test_bacnet_c_engine_requires_explicit_registration_and_never_falls_back(tmp_path, monkeypatch):
    executable = tmp_path / ("avic-bacnet-c-worker.exe" if os.name == "nt" else "avic-bacnet-c-worker")
    executable.write_bytes(b"placeholder executable")
    if os.name != "nt":
        executable.chmod(0o755)

    captured = {}

    class FakeAdapter:
        def __init__(self, **kwargs):
            captured.update(kwargs)

    monkeypatch.setattr(manager_module, "BacnetCWorkerPointAdapter", FakeAdapter)

    with CoreApplication(tmp_path / "data") as core:
        platform = Platform(name="AVIC Platform")
        project = Project(name="Project A", platform_id=platform.id)
        station = Station(name="Station A", project_id=project.id)
        core.repository.save(platform)
        core.repository.save(project)
        core.repository.save(station)
        instance = _bacnet_instance(station.id)

        with pytest.raises(RuntimeError, match="not registered"):
            core.driver_manager._build_bacnet_adapter(core, instance)

        registered = core.driver_manager.register_bacnet_c_worker_command(str(executable))
        assert registered == str(executable.resolve())
        adapter = core.driver_manager._build_bacnet_adapter(core, instance)

        assert isinstance(adapter, FakeAdapter)
        assert captured["worker_command"] == [str(executable.resolve())]
        assert captured["installation_id"] == platform.installation_id
        assert captured["project_id"] == project.id
        assert captured["station_id"] == station.id
        assert captured["driver_instance_id"] == instance.id
        assert captured["generation"] == 1
        assert captured["bindings"][0]["address"] == ("192.0.2.40", 47808)
        catalog_item = next(x for x in core.driver_manager.catalog() if x["driver_id"] == "bacnet-ip")
        assert "c" in catalog_item["supported_engines"]
        assert catalog_item["c_engine_available"] is True


def test_bacnet_c_worker_registration_requires_absolute_existing_executable(tmp_path):
    with CoreApplication(tmp_path / "data") as core:
        with pytest.raises(ValueError, match="absolute"):
            core.driver_manager.register_bacnet_c_worker_command("worker")
        with pytest.raises(ValueError, match="existing absolute"):
            core.driver_manager.register_bacnet_c_worker_command(str(tmp_path / "missing-worker"))
