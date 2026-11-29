from __future__ import annotations

import pytest

from avic_core.drivers.bacnet_c_worker_discovery import BacnetCWorkerDiscovery


class FakeWorker:
    instances = []

    def __init__(self, command, **scope):
        self.command = command
        self.scope = scope
        self.config = None
        self.request = None
        self.closed = False
        self.instances.append(self)

    def start(self, config):
        self.config = dict(config)

    def discover(self, request):
        self.request = dict(request)
        return {
            "protocol": "bacnet-ip",
            "response_count": 2,
            "timeout_ms": request["timeout_ms"],
            "devices": [
                {
                    "device_instance": 1234, "ip": "192.0.2.10", "port": 47808,
                    "max_apdu": 1476, "segmentation": 3, "vendor_id": 91,
                    "duplicate_device_instance": False,
                },
                {
                    "device_instance": 1235, "ip": "192.0.2.11", "port": 47808,
                    "max_apdu": 480, "segmentation": 0, "vendor_id": 65535,
                    "duplicate_device_instance": False,
                },
            ],
        }

    def close(self):
        self.closed = True


def make_discovery(**overrides):
    args = {
        "worker_command": ["/absolute/test/bacnet-worker"],
        "installation_id": "test-installation",
        "interface_name": "Ethernet",
        "interface_ipv4": "192.0.2.2",
        "udp_port": 47808,
        "timeout_seconds": 2.5,
        "worker_factory": FakeWorker,
    }
    args.update(overrides)
    return BacnetCWorkerDiscovery(**args)


def test_network_discovery_starts_standalone_worker_without_device_workers():
    FakeWorker.instances.clear()
    result = make_discovery().discover(low_limit=1000, high_limit=2000, max_results=64)

    worker = FakeWorker.instances[-1]
    assert worker.config["protocol"] == "bacnet-ip"
    assert worker.config["host"] == "192.0.2.2"
    assert worker.config["port"] == 47808
    assert worker.config["device_instance"] == 0
    assert worker.config["interface_name"] == "Ethernet"
    assert worker.config["interface_ipv4"] == "192.0.2.2"
    assert 1 <= worker.config["local_port"] <= 65535
    assert worker.config["local_port"] != 47808
    assert worker.request == {
        "timeout_ms": 2500, "max_results": 64,
        "low_limit": 1000, "high_limit": 2000,
    }
    assert result["response_count"] == 2
    assert result["devices"][0]["identity"]["manufacturer"] == "Trend Control Systems"
    assert result["devices"][0]["identity"]["model"] is None
    assert result["devices"][1]["identity"]["manufacturer"] is None
    assert result["devices"][1]["identity"]["confidence"] == "unknown"
    assert worker.closed is True


@pytest.mark.parametrize(
    "kwargs",
    [
        {"low_limit": 1},
        {"high_limit": 2},
        {"low_limit": 3, "high_limit": 2},
        {"low_limit": -1, "high_limit": 2},
        {"low_limit": 1, "high_limit": 4_194_304},
        {"max_results": 0},
        {"max_results": 513},
    ],
)
def test_network_discovery_rejects_invalid_bounds_before_process_start(kwargs):
    FakeWorker.instances.clear()
    with pytest.raises(ValueError):
        make_discovery().discover(**kwargs)
    assert FakeWorker.instances == []


def test_network_discovery_always_closes_worker_after_discovery_failure():
    class FailingWorker(FakeWorker):
        def discover(self, request):
            raise RuntimeError("simulated IPC failure")

    worker_factory = FailingWorker
    discovery = make_discovery(worker_factory=worker_factory)
    with pytest.raises(RuntimeError, match="simulated IPC failure"):
        discovery.discover()
    assert worker_factory.instances[-1].closed is True


def test_network_discovery_rejects_invalid_interface_and_timeout():
    with pytest.raises(ValueError, match="IPv4"):
        make_discovery(interface_ipv4="not-an-ip")
    with pytest.raises(ValueError, match="timeout"):
        make_discovery(timeout_seconds=31)
