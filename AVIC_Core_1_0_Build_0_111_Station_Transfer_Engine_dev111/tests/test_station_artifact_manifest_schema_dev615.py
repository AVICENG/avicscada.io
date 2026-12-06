import json
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator


SCHEMA_PATH = (
    Path(__file__).parents[1]
    / "docs"
    / "architecture"
    / "STATION_ARTIFACT_MANIFEST_V1.schema.json"
)


def _manifest(protocol):
    value = {
        "manifest_version": 1,
        "installation_id": "install-a",
        "project_id": "project-a",
        "station_id": "station-a",
        "driver_instance_id": "driver-a",
        "profile_id": "modbus-rtu-v1" if protocol == "modbus-rtu" else "field-profile-v1",
        "protocol": protocol,
        "artifact_generation": 12,
        "source_id": "source-a",
        "point_bindings": [],
    }
    if protocol in ("modbus-tcp", "modbus-rtu"):
        value["point_bindings"] = [{
            "unit_id": 1 if protocol == "modbus-rtu" else 0,
            "function": 3,
            "address": 100,
            "point_id": "ahu.supply_temp",
        }]
    else:
        value["point_bindings"] = [{
            "object_type": 0,
            "object_instance": 1,
            "property_id": 85,
            "point_id": "ahu.supply_temp",
        }]
    if protocol == "modbus-rtu":
        value["serial_config"] = {
            "endpoint": "/dev/ttyUSB0",
            "baud_rate": 9600,
            "parity": "E",
            "data_bits": 8,
            "stop_bits": 1,
            "rts_mode": "none",
            "timeout": 2.0,
        }
    return value


@pytest.fixture(scope="module")
def validator():
    schema = json.loads(SCHEMA_PATH.read_text(encoding="utf-8"))
    Draft202012Validator.check_schema(schema)
    return Draft202012Validator(schema)


@pytest.mark.parametrize("protocol", ["modbus-tcp", "modbus-rtu", "bacnet-ip"])
def test_station_artifact_manifest_accepts_protocol_specific_valid_bindings(validator, protocol):
    assert validator.is_valid(_manifest(protocol))


def test_rtu_requires_signed_serial_config(validator):
    value = _manifest("modbus-rtu")
    del value["serial_config"]
    assert not validator.is_valid(value)


def test_non_rtu_protocol_rejects_serial_config(validator):
    value = _manifest("modbus-tcp")
    value["serial_config"] = _manifest("modbus-rtu")["serial_config"]
    assert not validator.is_valid(value)


@pytest.mark.parametrize(
    ("field", "invalid"),
    [
        ("baud_rate", 12345),
        ("parity", "X"),
        ("data_bits", 9),
        ("stop_bits", 3),
        ("rts_mode", "automatic"),
        ("timeout", 30.0),
        ("endpoint", ""),
    ],
)
def test_rtu_rejects_invalid_signed_serial_settings(validator, field, invalid):
    value = _manifest("modbus-rtu")
    value["serial_config"][field] = invalid
    assert not validator.is_valid(value)


def test_rtu_rejects_broadcast_unit_id_and_unknown_serial_fields(validator):
    value = _manifest("modbus-rtu")
    value["point_bindings"][0]["unit_id"] = 0
    assert not validator.is_valid(value)

    value = _manifest("modbus-rtu")
    value["serial_config"]["baud_override"] = 19200
    assert not validator.is_valid(value)
