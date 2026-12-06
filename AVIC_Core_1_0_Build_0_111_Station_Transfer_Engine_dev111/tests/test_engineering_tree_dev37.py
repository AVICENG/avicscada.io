from fastapi.testclient import TestClient

from avic_core.ui.app import create_ui_app


def test_legacy_python_engineering_tree_endpoint_is_retired(tmp_path):
    app = create_ui_app(data_dir=str(tmp_path))
    with TestClient(app) as client:
        project = client.post('/api/projects', json={'name': 'Площадка А'}).json()
        station = client.post('/api/stations', json={
            'project_id': project['id'], 'name': 'Котельная'
        }).json()

        assert client.get('/api/engineering/tree').status_code == 404
        tree = client.get('/api/projects/tree').json()
        assert [item['id'] for item in tree['projects']] == [project['id']]
        assert [item['id'] for item in tree['stations']] == [station['id']]
        assert tree['stations'][0]['project_id'] == project['id']
        assert 'networks' not in tree['stations'][0]
        assert 'devices' not in tree['stations'][0]
        assert 'points' not in tree['stations'][0]


def test_fbd_documents_are_read_from_their_own_station_api(tmp_path):
    app = create_ui_app(data_dir=str(tmp_path))
    with TestClient(app) as client:
        project = client.post('/api/projects', json={'name': 'FBD API'}).json()
        station = client.post('/api/stations', json={
            'project_id': project['id'], 'name': 'AHU-01'
        }).json()
        created = client.post(f"/api/stations/{station['id']}/fbd-studio", json={
            'name': 'AHU logic',
            'data': {'format': 'AVIC-FBD-STRATEGY', 'version': '1.1.1',
                     'pages': [{'id': 'p1', 'name': 'Main', 'modules': []}],
                     'links': [], 'references': [], 'fbdPoints': []}
        })
        assert created.status_code == 201, created.text
        listed = client.get(f"/api/stations/{station['id']}/fbd-studio").json()
        assert listed['documents'][0]['id'] == created.json()['id']
        assert client.get(f"/api/fbd-studio/{created.json()['id']}").json()['data']['pages'][0]['id'] == 'p1'


def test_project_station_api_preserves_archived_filter_without_engineering_tree(tmp_path):
    app = create_ui_app(data_dir=str(tmp_path))
    with TestClient(app) as client:
        project = client.post('/api/projects', json={'name': 'Архив'}).json()
        client.patch(f"/api/projects/{project['id']}", json={
            'expected_version': 1, 'archived': True
        })
        assert client.get('/api/projects/tree').json()['projects'] == []
        archived = client.get('/api/projects/tree?include_archived=true').json()
        assert archived['projects'][0]['id'] == project['id']
        assert archived['stations'] == []
