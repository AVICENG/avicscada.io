from __future__ import annotations

from pathlib import Path
from types import SimpleNamespace
from uuid import uuid4

import pytest

from avic_core.drivers.binding_contracts import MqttPointBinding
from avic_core.drivers.manager import DriverInstance, DriverManagerService
from avic_core.drivers.mqtt_topics import mqtt_topic_matches


class FakePointRuntime:
    pass


def test_driver_manager_rejects_mqtt_tls_until_native_credential_handoff(tmp_path):
    ca_file = tmp_path / "broker-ca.pem"
    ca_file.write_text("test CA placeholder", encoding="utf-8")
    instance = DriverInstance(
        name="MQTT test", station_id=str(uuid4()), driver_id="mqtt",
        protocol="MQTT 3.1.1", config={
            "host": "broker.example", "tls_ca_certs": str(ca_file),
            "bindings": [{"point_id": "point-1", "topic": "site/ahu/temp"}],
        },
    )
    with pytest.raises(ValueError, match="MQTT C Worker TLS is not enabled"):
        DriverManagerService._build_mqtt_adapter(
            object(), SimpleNamespace(point_runtime=FakePointRuntime()), instance,
        )


def test_driver_manager_selects_native_c_worker_without_importing_paho(monkeypatch):
    called = {}

    def build(self, core, instance, cfg, bindings):
        called["engine"] = cfg["engine"]
        called["host"] = cfg["host"]
        called["bindings"] = bindings
        return "native-mqtt-adapter"

    monkeypatch.setattr(DriverManagerService, "_build_mqtt_c_worker_adapter", build)
    instance = DriverInstance(
        name="MQTT native", station_id=str(uuid4()), driver_id="mqtt",
        protocol="MQTT 3.1.1", config={
            "engine": "c", "host": "broker.local", "protocol": "3.1.1",
            "bindings": [{"point_id": "p1", "topic": "plant/temp", "qos": 2}],
        },
    )
    service = object.__new__(DriverManagerService)
    result = DriverManagerService._build_mqtt_adapter(
        service, SimpleNamespace(point_runtime=FakePointRuntime()), instance,
    )
    assert result == "native-mqtt-adapter"
    assert called["engine"] == "c"
    assert called["host"] == "broker.local"
    assert called["bindings"][0].qos == 2


def test_driver_manager_rejects_mqtt5_for_native_c_worker(monkeypatch):
    def unexpected_build(*args, **kwargs):
        pytest.fail("MQTT 5.0 must be rejected before constructing the C Worker")

    monkeypatch.setattr(DriverManagerService, "_build_mqtt_c_worker_adapter", unexpected_build)
    instance = DriverInstance(
        name="MQTT native", station_id=str(uuid4()), driver_id="mqtt",
        protocol="MQTT 5.0", config={
            "engine": "c", "host": "broker.local", "protocol": "5.0",
            "bindings": [{"point_id": "p1", "topic": "plant/temp", "qos": 2}],
        },
    )
    service = object.__new__(DriverManagerService)
    with pytest.raises(ValueError, match="MQTT 3.1.1 only"):
        DriverManagerService._build_mqtt_adapter(
            service, SimpleNamespace(point_runtime=FakePointRuntime()), instance,
        )


@pytest.mark.parametrize(
    ("topic_filter", "topic", "expected"),
    [
        ("plant/+/temp", "plant/ahu/temp", True),
        ("plant/+/temp", "plant/ahu/zone1/temp", False),
        ("plant/#", "plant", True),
        ("plant/#", "plant/ahu/temp", True),
        ("plant/ahu/temp", "plant/ahu/temp", True),
        ("plant/ahu/temp", "plant/ahu/humidity", False),
        ("#", "$SYS/broker/uptime", False),
        ("$SYS/#", "$SYS/broker/uptime", True),
        ("plant/+/temp", "plant//temp", True),
    ],
)
def test_mqtt_topic_filter_matching(topic_filter, topic, expected):
    assert mqtt_topic_matches(topic_filter, topic) is expected


def test_mqtt_topic_filter_rejects_misplaced_wildcards():
    with pytest.raises(ValueError, match="wildcards"):
        MqttPointBinding("bad", "plant/ahu#")
    with pytest.raises(ValueError, match="wildcards"):
        MqttPointBinding("bad", "plant/#/temp")
