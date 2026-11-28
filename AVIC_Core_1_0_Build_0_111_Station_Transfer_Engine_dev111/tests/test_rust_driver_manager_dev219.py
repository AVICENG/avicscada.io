from __future__ import annotations

from types import SimpleNamespace

import pytest

from avic_core.application import CoreApplication
from avic_core.drivers.manager import DriverManagerService


def test_core_does_not_expose_a_rust_protocol_worker_registration(tmp_path):
    with CoreApplication(tmp_path / "data") as core:
        assert not hasattr(core.driver_manager, "register_rust_worker_command")


def test_modbus_runtime_rejects_legacy_rust_protocol_engine():
    service = DriverManagerService.__new__(DriverManagerService)
    instance = SimpleNamespace(config={
        "engine": "rust",
        "host": "192.0.2.10",
        "bindings": [{"point_id": "point-1", "function": 3, "address": 0}],
    })
    with pytest.raises(ValueError, match="только C Worker"):
        service._build_modbus_adapter(None, instance)
