from concurrent.futures import ThreadPoolExecutor
from threading import Barrier

from avic_core.domain.models import (
    Device,
    DriverInstance,
    Point,
    PointDirection,
    PointQuality,
)
from avic_core.points.runtime import PointRuntimeService
from avic_core.repository.sqlite_repository import SQLiteRepository


def test_point_runtime_publication_is_atomic_across_service_instances(tmp_path):
    repository = SQLiteRepository(tmp_path / "objects.sqlite3")
    station_id = "e8c2f09e-5d1b-4b13-9e18-9c7d7b6e4a10"
    driver = DriverInstance(name="BACnet driver", station_id=station_id)
    device = Device(
        name="BACnet device",
        station_id=station_id,
        driver_instance_id=driver.id,
    )
    point = Point(
        name="Fan status",
        device_id=device.id,
        data_type="binary-input",
        direction=PointDirection.INPUT,
        quality=PointQuality.UNCERTAIN,
    )
    repository.save(driver)
    repository.save(device)
    repository.save(point)

    first_runtime = PointRuntimeService(repository)
    second_runtime = PointRuntimeService(repository)

    # Reproduce the old read-before-BEGIN race deterministically: two independent
    # Runtime service instances both read the same point revision before either
    # attempts its optimistic save. The fixed implementation reads inside
    # BEGIN IMMEDIATE and therefore serializes the complete read-modify-write.
    stale_read_barrier = Barrier(2)
    original_get = repository.get

    def synchronized_get(entity_id, model_type, *, connection=None):
        result = original_get(entity_id, model_type, connection=connection)
        if entity_id == point.id and connection is None:
            stale_read_barrier.wait(timeout=5)
        return result

    repository.get = synchronized_get
    try:
        with ThreadPoolExecutor(max_workers=2) as pool:
            publish = pool.submit(
                first_runtime.publish,
                point.id,
                True,
                source_driver_id=driver.id,
            )
            mark = pool.submit(
                second_runtime.mark_quality,
                point.id,
                PointQuality.UNCERTAIN,
                source_driver_id=driver.id,
            )
            publish.result(timeout=10)
            mark.result(timeout=10)
    finally:
        repository.get = original_get

    stored, revision = repository.get(point.id, Point)
    assert revision == 3
    assert stored.value is True
    assert stored.quality in {PointQuality.GOOD, PointQuality.UNCERTAIN}
    assert first_runtime.read(point.id).revision == 3
