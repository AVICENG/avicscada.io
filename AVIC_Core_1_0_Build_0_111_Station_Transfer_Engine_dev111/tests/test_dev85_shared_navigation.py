from fastapi.testclient import TestClient
from avic_core.ui import create_ui_app


def test_all_workspaces_have_shared_project_navigation_drawer(tmp_path):
    client = TestClient(create_ui_app(data_dir=str(tmp_path)))
    for route in ("/", "/logic", "/graphics", "/pages"):
        response = client.get(route)
        assert response.status_code == 200
        html = response.text
        assert 'aria-label="Общая навигация AVIC"' in html
        assert 'id="avicSharedTreeToggle"' in html
        assert 'id="avic-shared-tree"' in html
        for key in ("home", "projects", "network", "devices", "points", "graphics", "logic", "repository", "alarms", "trends", "security", "diagnostics"):
            assert f'data-rail-page="{key}"' in html
    assert client.get("/api/projects/tree").status_code == 200
    assert client.get("/api/engineering/tree").status_code == 404


def test_shared_navigation_uses_project_station_api_not_legacy_tree(tmp_path):
    html = TestClient(create_ui_app(data_dir=str(tmp_path))).get("/logic").text
    assert "api/projects/tree" in html
    assert "/api/engineering/tree" not in html
    assert "refreshPointValues" not in html


def test_fbd_workspace_polls_shared_runtime_and_displays_live_bound_values(tmp_path):
    html = TestClient(create_ui_app(data_dir=str(tmp_path))).get("/logic").text
    assert "refreshLivePointValues" in html
    assert "/api/engineering/points/runtime" in html
    assert "liveBound" in html
    assert "LIVE" in html
    assert "setInterval(refreshLivePointValues,2000)" in html
