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
    database = tmp_path / "objects.sqlite3"
    first_repository = SQLiteRepository(database)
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
    first_repository.save(driver)
    first_repository.save(device)
    first_repository.save(point)

    # Separate repository instances mean separate SQLite connections and
    # separate Python locks. BEGIN IMMEDIATE must serialize the complete
    # read/validate/update/save transaction at the database boundary.
    second_repository = SQLiteRepository(database)
    first_runtime = PointRuntimeService(first_repository)
    second_runtime = PointRuntimeService(second_repository)
    start_barrier = Barrier(2)

    def publish_sample():
        start_barrier.wait(timeout=5)
        return first_runtime.publish(
            point.id,
            True,
            source_driver_id=driver.id,
        )

    def mark_uncertain():
        start_barrier.wait(timeout=5)
        return second_runtime.mark_quality(
            point.id,
            PointQuality.UNCERTAIN,
            source_driver_id=driver.id,
        )

    with ThreadPoolExecutor(max_workers=2) as pool:
        publish = pool.submit(publish_sample)
        mark = pool.submit(mark_uncertain)
        publish.result(timeout=10)
        mark.result(timeout=10)

    stored, revision = first_repository.get(point.id, Point)
    assert revision == 3
    assert stored.value is True
    assert stored.quality in {PointQuality.GOOD, PointQuality.UNCERTAIN}
    assert first_runtime.read(point.id).revision == 3
