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


def test_driver_manager_fails_closed_for_dev267_until_rust_supervisor_and_wal_acceptance():
    instance = DriverInstance(
        name="MQTT prototype", station_id=str(uuid4()), driver_id="mqtt",
        protocol="MQTT 3.1.1", config={
            "engine": "c", "host": "broker.example",
            "bindings": [{"point_id": "point-1", "topic": "site/ahu/temp"}],
        },
    )
    with pytest.raises(RuntimeError, match="PROTOTYPE / LEGACY INTEGRATION PATH"):
        DriverManagerService._build_mqtt_adapter(
            object(), SimpleNamespace(point_runtime=FakePointRuntime()), instance,
        )


def test_driver_manager_does_not_fallback_to_python_mqtt_engine():
    instance = DriverInstance(
        name="MQTT legacy", station_id=str(uuid4()), driver_id="mqtt",
        protocol="MQTT 3.1.1", config={"engine": "python"},
    )
    with pytest.raises(RuntimeError, match="runtime activation is disabled"):
        DriverManagerService._build_mqtt_adapter(
            object(), SimpleNamespace(point_runtime=FakePointRuntime()), instance,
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
