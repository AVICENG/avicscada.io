from avic_core.drivers.bacnet_c_worker_adapter import BacnetCWorkerPointAdapter
from avic_core.network.identity import DeviceIdentityResolver, IdentityConfidence


class _Worker:
    def discover(self, request):
        assert request["timeout_ms"] == 500
        return {
            "protocol": "bacnet-ip",
            "response_count": 2,
            "devices": [
                {"device_instance": 1, "vendor_id": 91, "ip": "192.0.2.10", "port": 47808},
                {"device_instance": 2, "vendor_id": 65000, "ip": "192.0.2.11", "port": 47808},
            ],
        }


def test_discovery_enriches_confirmed_vendor_id_without_guessing_model():
    adapter = BacnetCWorkerPointAdapter.__new__(BacnetCWorkerPointAdapter)
    adapter._closed = False
    adapter.timeout_ms = 3000
    adapter._workers = {("192.0.2.10", 47808, 1): _Worker()}
    adapter.identity_resolver = DeviceIdentityResolver()

    result = adapter.discover(timeout_ms=500, max_results=10)

    known, unknown = result["devices"]
    assert known["identity"]["manufacturer"] == "Trend Control Systems"
    assert known["identity"]["manufacturer_source"] == "bacnet/ip.vendor_id:91"
    assert known["identity"]["confidence"] == IdentityConfidence.CONFIRMED.value
    assert known["identity"]["model"] is None
    assert unknown["identity"]["manufacturer"] is None
    assert unknown["identity"]["model"] is None
    assert unknown["identity"]["confidence"] == IdentityConfidence.UNKNOWN.value
    assert result["response_count"] == 2
