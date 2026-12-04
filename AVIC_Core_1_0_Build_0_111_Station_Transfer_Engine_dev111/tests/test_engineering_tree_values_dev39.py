from fastapi.testclient import TestClient

from avic_core.domain.models import Device, DriverInstance, Point, PointQuality
from avic_core.ui import app as ui_module
from avic_core.ui.app import create_ui_app


def test_bacnet_read_fails_closed_without_rust_station_runtime(tmp_path):
    app = create_ui_app(data_dir=str(tmp_path))
    with TestClient(app) as client:
        project = client.post('/api/projects', json={'name': 'P'}).json()
        station = client.post('/api/stations', json={'project_id': project['id'], 'name': 'S'}).json()
        driver = DriverInstance(name='BACnet/IP', station_id=station['id'], package_id='bacnet-ip',
            configuration={'interface_id': 'eth0', 'network_id': 'lan', 'udp_port': 47808})
        app.state.core.repository.save(driver)
        device = Device(name='Trend IQ3', station_id=station['id'], driver_instance_id=driver.id,
            address='10.10.10.2', protocol='bacnet/ip', network_id='lan',
            native_identity='bacnet:device:1001@10.10.10.2')
        app.state.core.repository.save(device)
        point = Point(name='Supply temperature', device_id=device.id,
            native_identity='bacnet:object:0:1', unit='')
        app.state.core.repository.save(point)
        before, _ = app.state.core.repository.get(point.id, Point)

        response = client.post(f'/api/engineering/devices/{device.id}/read-values')
        assert response.status_code == 503
        assert "disabled in Python" in response.text

        after, _ = app.state.core.repository.get(point.id, Point)
        assert after.value == before.value
        assert after.quality == before.quality
        assert after.timestamp == before.timestamp

def test_tree_ui_labels_manual_refresh_and_value_badges():
    from pathlib import Path
    html = (Path(ui_module.__file__).parent / 'static' / 'index.html').read_text(encoding='utf-8')
    assert 'point-value' in html
    assert 'readSelectedDeviceValues' in html
    assert 'Опросить сейчас' in html
    assert 'Автоопрос · 30 с' in html
    assert 'setInterval' in html
    assert 'COMM_LOST' in html
