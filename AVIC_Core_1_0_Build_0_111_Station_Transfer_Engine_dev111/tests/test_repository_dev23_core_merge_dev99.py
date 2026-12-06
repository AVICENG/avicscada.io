from fastapi.testclient import TestClient
from avic_core.ui import create_ui_app


def test_repository_opens_new_graphics_workbench_not_legacy_pages(tmp_path):
    client = TestClient(create_ui_app(data_dir=str(tmp_path)))
    response = client.get("/repository")
    assert response.status_code == 200
    assert "Repository · Graphics Workbench" in response.text
    assert "Объёмная SVG-библиотека" in response.text
    assert "Импортировать в библиотеку станции" in response.text
    assert "Web Pages · Unified Editor" not in response.text


def test_project_station_navigation_does_not_own_repository_hierarchy(tmp_path):
    client = TestClient(create_ui_app(data_dir=str(tmp_path)))
    project = client.post("/api/projects", json={"name": "P", "description": ""}).json()
    station = client.post("/api/stations", json={"project_id": project["id"], "name": "S", "description": ""}).json()
    tree = client.get("/api/projects/tree").json()
    assert tree["projects"][0]["id"] == project["id"]
    assert tree["stations"][0]["id"] == station["id"]
    assert "repository" not in tree["stations"][0]
    assert client.get("/api/engineering/tree").status_code == 404


def test_repository_editor_is_opened_directly_with_station_scope(tmp_path):
    client = TestClient(create_ui_app(data_dir=str(tmp_path)))
    project = client.post("/api/projects", json={"name": "P", "description": ""}).json()
    station = client.post("/api/stations", json={"project_id": project["id"], "name": "S", "description": ""}).json()
    home = client.get("/").text
    assert 'data-kind="repository-item"' not in home
    workspace = client.get(f"/repository?station={station['id']}&section=GraphicsRepository")
    assert workspace.status_code == 200
    assert "Repository · Graphics Workbench" in workspace.text
    legacy = client.get("/pages")
    assert legacy.status_code == 200
    assert "Repository · Graphics Workbench" in legacy.text


def test_repository_page_builder_is_directly_addressable_not_a_synthetic_tree_branch(tmp_path):
    client = TestClient(create_ui_app(data_dir=str(tmp_path)))
    project = client.post("/api/projects", json={"name": "P", "description": ""}).json()
    station = client.post("/api/stations", json={"project_id": project["id"], "name": "S", "description": ""}).json()

    home = client.get("/")
    assert home.status_code == 200
    assert 'data-kind="repository-item"' not in home.text

    page_builder = client.get(f"/repository?station={station['id']}&section=WebApplication")
    assert page_builder.status_code == 200
    assert "Библиотека элементов" in page_builder.text
    assert "Загрузить изображение с компьютера" in page_builder.text
    assert "Опубликовать" in page_builder.text
    assert "pages.html" not in page_builder.text

    graphics = client.get(f"/repository?station={station['id']}&section=GraphicsRepository")
    assert graphics.status_code == 200
    assert "Repository · Graphics Workbench" in graphics.text


def test_ui_health_reports_actual_dev109_version(tmp_path):
    client = TestClient(create_ui_app(data_dir=str(tmp_path)))
    response = client.get("/api/ui/health")
    assert response.status_code == 200
    assert response.json()["version"] == "1.0.0.dev109"
