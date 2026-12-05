import json
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator


SCHEMA_PATH = (
    Path(__file__).parents[1]
    / "docs"
    / "architecture"
    / "WORKER_ARTIFACT_MANIFEST_V1.schema.json"
)


def _valid_manifest(driver_id="bacnet-ip", platform="linux-x86_64"):
    digest = "a" * 64
    return {
        "manifest_version": 1,
        "driver_id": driver_id,
        "worker_version": "1.2.3",
        "platform": platform,
        "artifact_id": f"{driver_id}/1.2.3/{platform}/sha256:{digest}",
        "executable": {
            "filename": "avic-worker" if platform.startswith("linux") else "avic-worker.exe",
            "size_bytes": 4096,
            "sha256": digest,
        },
        "host_compatibility": {"min_version": "1.0.0", "max_version": None},
        "protocol_contract": {
            "worker_ipc_version": 1,
            "control_protocol_version": 2,
            "config_schema_version": 1,
        },
        "point_binding_schema_version": 1,
        "build_provenance": {
            "repository": "AVICENG/avicscada.io",
            "commit_sha": "b" * 40,
            "workflow_file": ".github/workflows/worker-release.yml",
            "run_id": 123456,
        },
        "test_evidence": {
            "ctest_suite_id": "ctest-bacnet-ip-linux",
            "supervisor_integration_suite_id": "supervisor-bacnet-ip-linux",
        },
    }


@pytest.fixture(scope="module")
def validator():
    schema = json.loads(SCHEMA_PATH.read_text(encoding="utf-8"))
    Draft202012Validator.check_schema(schema)
    return Draft202012Validator(schema)


@pytest.mark.parametrize(
    ("driver_id", "platform"),
    [
        ("bacnet-ip", "linux-x86_64"),
        ("bacnet-ip", "windows-x86_64"),
        ("modbus-tcp", "linux-x86_64"),
        ("modbus-tcp", "windows-x86_64"),
        ("modbus-rtu", "linux-x86_64"),
        ("modbus-rtu", "windows-x86_64"),
    ],
)
def test_manifest_v1_accepts_each_supported_driver_platform(validator, driver_id, platform):
    manifest = _valid_manifest(driver_id, platform)
    assert validator.is_valid(manifest)


def test_manifest_v1_rejects_unknown_top_level_and_nested_fields(validator):
    manifest = _valid_manifest()
    manifest["unsigned_override"] = True
    assert not validator.is_valid(manifest)

    manifest = _valid_manifest()
    manifest["executable"]["path"] = "../../untrusted/worker"
    assert not validator.is_valid(manifest)


@pytest.mark.parametrize(
    ("path", "value"),
    [
        (("manifest_version",), 2),
        (("driver_id",), "snmp"),
        (("platform",), "linux-aarch64"),
        (("worker_version",), "01.2.3"),
        (("executable", "sha256"), "not-a-digest"),
        (("executable", "size_bytes"), 0),
        (("protocol_contract", "worker_ipc_version"), 0),
        (("build_provenance", "commit_sha"), "short"),
        (("build_provenance", "run_id"), 0),
    ],
)
def test_manifest_v1_rejects_invalid_identity_and_evidence_fields(validator, path, value):
    manifest = _valid_manifest()
    target = manifest
    for key in path[:-1]:
        target = target[key]
    target[path[-1]] = value
    assert not validator.is_valid(manifest)


def test_schema_grammar_does_not_replace_cross_field_artifact_id_validation(validator):
    manifest = _valid_manifest()
    manifest["artifact_id"] = "modbus-tcp/9.9.9/windows-x86_64/sha256:" + "c" * 64
    # The JSON Schema constrains the identifier's grammar. Cross-field equality
    # is deliberately checked by the admission implementation, not JSON Schema.
    assert validator.is_valid(manifest)
    expected = (
        f"{manifest['driver_id']}/{manifest['worker_version']}/"
        f"{manifest['platform']}/sha256:{manifest['executable']['sha256']}"
    )
    assert manifest["artifact_id"] != expected


def test_manifest_v1_rejects_secrets_and_non_release_metadata(validator):
    manifest = _valid_manifest()
    manifest["credentials"] = {"password": "must-never-ship"}
    assert not validator.is_valid(manifest)
