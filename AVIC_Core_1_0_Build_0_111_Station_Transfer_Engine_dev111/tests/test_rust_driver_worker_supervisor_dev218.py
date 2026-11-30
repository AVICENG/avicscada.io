from __future__ import annotations

import os
import sys
import textwrap
import time

import pytest

from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError


FAKE_WORKER = textwrap.dedent(r"""
    import sys
    from datetime import datetime, timezone
    from uuid import uuid4
    from avic_core.drivers.ipc import DriverEnvelope, read_frame, write_frame

    seq = 0
    for request in iter(lambda: read_frame(sys.stdin.buffer), None):
        seq += 1
        if request.kind == "initialize":
            kind, payload, stop = "initialized", {"protocol": "avic.driver.ipc", "version": 1, "worker_version": "test"}, False
        elif request.kind == "configure":
            kind, payload, stop = "configured", {"configured": True}, False
        elif request.kind == "start":
            kind, payload, stop = "status", {"state": "RUNNING"}, False
        elif request.kind == "read":
            kind, payload, stop = "read_result", {"transport_ok": True, "result": {"value": 42}}, False
        elif request.kind == "get_status":
            kind, payload, stop = "status", {"state": "RUNNING"}, False
        elif request.kind == "stop":
            kind, payload, stop = "status", {"state": "STOPPED"}, False
        elif request.kind == "shutdown":
            kind, payload, stop = "status", {"shutdown": True}, True
        else:
            kind, payload, stop = "error", {"code": "UNKNOWN"}, False
        response = DriverEnvelope(
            contract=request.contract, version=request.version, message_id=str(uuid4()),
            kind=kind, installation_id=request.installation_id, project_id=request.project_id,
            station_id=request.station_id, driver_instance_id=request.driver_instance_id,
            worker_id=request.worker_id, generation=request.generation, sequence=seq,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=request.message_id, payload=payload,
        )
        write_frame(sys.stdout.buffer, response)
        if stop:
            break
""")


EVENT_WORKER = textwrap.dedent(r"""
    import sys
    from datetime import datetime, timezone
    from uuid import uuid4
    from avic_core.drivers.ipc import DriverEnvelope, read_frame, write_frame

    seq = 0
    def send(request, kind, payload, correlation_id):
        global seq
        seq += 1
        frame = DriverEnvelope(
            contract=request.contract, version=request.version, message_id=str(uuid4()),
            kind=kind, installation_id=request.installation_id, project_id=request.project_id,
            station_id=request.station_id, driver_instance_id=request.driver_instance_id,
            worker_id=request.worker_id, generation=request.generation, sequence=seq,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=correlation_id, payload=payload,
        )
        write_frame(sys.stdout.buffer, frame)

    for request in iter(lambda: read_frame(sys.stdin.buffer), None):
        if request.kind == "initialize":
            send(request, "initialized", {"protocol":"avic.driver.ipc","version":1,"worker_version":"events"}, request.message_id)
        elif request.kind == "configure":
            send(request, "configured", {"configured":True}, request.message_id)
        elif request.kind == "start":
            send(request, "status", {"state":"RUNNING"}, request.message_id)
        elif request.kind == "read":
            count = int(request.payload.get("event_count", 1))
            event_class = request.payload.get("event_class", "sample")
            event_kind = request.payload.get("event_kind", "event")
            for index in range(count):
                send(request, event_kind, {"event_class":event_class,"topic":"plant/temperature","value":index}, None)
            send(request, "read_result", {"result":{"value":42}}, request.message_id)
        elif request.kind == "stop":
            send(request, "status", {"state":"STOPPED"}, request.message_id)
        elif request.kind == "shutdown":
            send(request, "status", {"shutdown":True}, request.message_id)
            break
""")


EOF_LIVE_WORKER = textwrap.dedent(r"""
    import os, sys, time
    from datetime import datetime, timezone
    from uuid import uuid4
    from avic_core.drivers.ipc import DriverEnvelope, read_frame, write_frame

    seq = 0
    def send(request, kind, payload):
        global seq
        seq += 1
        frame = DriverEnvelope(
            contract=request.contract, version=request.version, message_id=str(uuid4()),
            kind=kind, installation_id=request.installation_id, project_id=request.project_id,
            station_id=request.station_id, driver_instance_id=request.driver_instance_id,
            worker_id=request.worker_id, generation=request.generation, sequence=seq,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=request.message_id, payload=payload,
        )
        write_frame(sys.stdout.buffer, frame)

    for request in iter(lambda: read_frame(sys.stdin.buffer), None):
        if request.kind == "initialize":
            send(request, "initialized", {"protocol":"avic.driver.ipc","version":1,"worker_version":"eof-live"})
        elif request.kind == "configure":
            send(request, "configured", {"configured":True})
        elif request.kind == "start":
            send(request, "status", {"state":"RUNNING"})
            # Let the parent finish start(), then break IPC while remaining alive.
            time.sleep(0.1)
            os.close(1)
            time.sleep(30)
""")


def test_stdout_eof_fences_worker_immediately_and_terminates_orphan():
    worker = make_worker(EOF_LIVE_WORKER, timeout=2)
    worker.start({"protocol": "modbus-tcp"})
    deadline = time.monotonic() + 3
    while not worker.diagnostics()["reader_failed"] and time.monotonic() < deadline:
        time.sleep(0.005)
    fenced = worker.diagnostics()
    assert fenced["reader_failed"] is True, fenced
    assert fenced["started"] is False, fenced
    with pytest.raises(NativeWorkerError, match="not started"):
        worker.read({"protocol": "modbus-tcp"})
    deadline = time.monotonic() + 4
    while worker.diagnostics()["process_alive"] and time.monotonic() < deadline:
        time.sleep(0.02)
    diagnostics = worker.diagnostics()
    assert diagnostics["process_alive"] is False, diagnostics
    assert diagnostics["exit_code"] is not None, diagnostics
    worker.close()


MALFORMED_STREAM_LIVE_WORKER = textwrap.dedent(r"""
    import signal, sys, time
    from datetime import datetime, timezone
    from uuid import uuid4
    from avic_core.drivers.ipc import DriverEnvelope, read_frame, write_frame

    try:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
    except (AttributeError, OSError, ValueError):
        pass

    seq = 0
    for request in iter(lambda: read_frame(sys.stdin.buffer), None):
        seq += 1
        if request.kind == "initialize":
            kind, payload = "initialized", {"protocol":"avic.driver.ipc","version":1,"worker_version":"malformed-live"}
        elif request.kind == "configure":
            kind, payload = "configured", {"configured":True}
        elif request.kind == "start":
            kind, payload = "status", {"state":"RUNNING"}
        else:
            continue
        frame = DriverEnvelope(
            contract=request.contract, version=request.version, message_id=str(uuid4()),
            kind=kind, installation_id=request.installation_id, project_id=request.project_id,
            station_id=request.station_id, driver_instance_id=request.driver_instance_id,
            worker_id=request.worker_id, generation=request.generation, sequence=seq,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=request.message_id, payload=payload,
        )
        write_frame(sys.stdout.buffer, frame)
        if request.kind == "start":
            # Corrupt the next frame and remain alive while ignoring graceful termination.
            sys.stdout.buffer.write(b"\\x00\\x00\\x00\\x01{")
            sys.stdout.buffer.flush()
            time.sleep(30)
""")


def test_malformed_stdout_fences_and_kills_unresponsive_worker():
    worker = make_worker(MALFORMED_STREAM_LIVE_WORKER, timeout=2)
    # The reader may detect malformed stdout before start() returns. Both
    # schedules are valid; the worker must be fenced and reaped in either case.
    try:
        worker.start({"protocol": "modbus-tcp"})
    except NativeWorkerError:
        pass
    deadline = time.monotonic() + 6
    while worker.diagnostics()["process_alive"] and time.monotonic() < deadline:
        time.sleep(0.02)
    diagnostics = worker.diagnostics()
    assert diagnostics["reader_failed"] is True, diagnostics
    assert diagnostics["started"] is False, diagnostics
    assert diagnostics["process_alive"] is False, diagnostics
    assert diagnostics["exit_code"] is not None, diagnostics
    worker.close()


def make_worker(program=FAKE_WORKER, *, timeout=2):
    return NativeDriverWorker(
        [sys.executable, "-u", "-c", program],
        installation_id="install-1", project_id="project-1",
        station_id="station-1", driver_instance_id="driver-1",
        generation=1, timeout_seconds=timeout,
    )


def test_rust_worker_supervisor_lifecycle_and_read_round_trip():
    worker = make_worker()
    worker.start({"protocol": "modbus-tcp", "host": "127.0.0.1"})
    assert worker.diagnostics()["process_alive"] is True
    result = worker.read({"protocol": "modbus-tcp", "point_external_id": "p1"})
    assert result == {"transport_ok": True, "result": {"value": 42}}
    worker.close()
    assert worker.diagnostics()["process_alive"] is False
    assert worker.diagnostics()["reader_failed"] is False


def test_rust_worker_requires_absolute_existing_executable():
    with pytest.raises(ValueError, match="absolute"):
        NativeDriverWorker(
            ["python"], installation_id="i", project_id="p", station_id="s",
            driver_instance_id="d", generation=1,
        )


def test_rust_worker_timeout_terminates_unresponsive_process():
    slow_worker = textwrap.dedent(r"""
        import sys, time
        from datetime import datetime, timezone
        from uuid import uuid4
        from avic_core.drivers.ipc import DriverEnvelope, read_frame, write_frame
        seq = 0
        for request in iter(lambda: read_frame(sys.stdin.buffer), None):
            seq += 1
            if request.kind == "read":
                time.sleep(3)
                continue
            if request.kind == "initialize":
                kind, payload = "initialized", {"protocol": "avic.driver.ipc", "version": 1, "worker_version": "test"}
            elif request.kind == "configure":
                kind, payload = "configured", {"configured": True}
            else:
                kind, payload = "status", {"state": "RUNNING"}
            response = DriverEnvelope(
                contract=request.contract, version=request.version, message_id=str(uuid4()),
                kind=kind, installation_id=request.installation_id, project_id=request.project_id,
                station_id=request.station_id, driver_instance_id=request.driver_instance_id,
                worker_id=request.worker_id, generation=request.generation, sequence=seq,
                sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
                correlation_id=request.message_id, payload=payload,
            )
            write_frame(sys.stdout.buffer, response)
    """)
    # Keep startup allowance independent from the read timeout. The worker
    # deliberately stalls reads for 3s; a 2s request deadline still proves
    # timeout termination without making process startup depend on a 200ms
    # scheduling window on loaded Windows CI runners.
    worker = make_worker(slow_worker, timeout=2.0)
    worker.start({"protocol": "modbus-tcp"})
    with pytest.raises(Exception, match="timed out"):
        worker.read({"protocol": "modbus-tcp"})
    assert worker.diagnostics()["process_alive"] is False


def test_async_event_before_response_does_not_consume_command_response():
    worker = make_worker(EVENT_WORKER)
    worker.start({"protocol": "mqtt"})
    result = worker.read({"event_count": 1})
    events = worker.drain_events()
    assert result == {"result": {"value": 42}}
    assert len(events) == 1
    assert events[0].kind == "event"
    assert events[0].correlation_id is None
    assert events[0].payload["value"] == 0
    worker.close()


def test_async_event_queue_overflow_drops_only_replaceable_samples_and_counts_them():
    # This deliberately serializes 300 IPC frames; allow slower Windows CI runners
    # enough time without changing the production worker timeout.
    worker = make_worker(EVENT_WORKER, timeout=10)
    worker.start({"protocol": "mqtt"})
    result = worker.read({"event_count": 300, "event_class": "sample"})
    diagnostics = worker.diagnostics()
    events = worker.drain_events()
    assert result == {"result": {"value": 42}}
    assert len(events) == worker.EVENT_QUEUE_CAPACITY
    assert diagnostics["event_received_count"] == 300
    assert diagnostics["event_overflow_count"] == 44
    assert diagnostics["event_queue_depth"] == worker.EVENT_QUEUE_CAPACITY
    worker.close()


def test_critical_event_queue_overflow_fences_worker():
    worker = make_worker(EVENT_WORKER)
    worker.start({"protocol": "mqtt"})
    with pytest.raises(NativeWorkerError, match="critical asynchronous event queue overflow"):
        worker.read({"event_count": 300, "event_class": "alarm"})
    assert worker.diagnostics()["process_alive"] is False
    assert worker.diagnostics()["event_overflow_count"] == 1


def test_async_event_stream_and_response_share_one_sequence_guard():
    worker = make_worker(EVENT_WORKER)
    worker.start({"protocol": "mqtt"})
    worker.read({"event_count": 3})
    assert worker.diagnostics()["inbound_sequence_gaps"] == 0
    worker.close()


def test_event_drain_limit_is_validated():
    worker = make_worker()
    with pytest.raises(ValueError, match="max_items"):
        worker.drain_events(0)



@pytest.mark.parametrize(
    "event_kind",
    ["sample", "device_discovered", "point_discovered", "fault", "diagnostics", "status"],
)
def test_documented_async_event_kinds_are_routed(event_kind):
    worker = make_worker(EVENT_WORKER)
    worker.start({"protocol": "mqtt"})
    worker.read({"event_count": 1, "event_kind": event_kind})
    event = worker.next_event(timeout_seconds=1.0)
    assert event is not None
    assert event.kind == event_kind
    assert event.correlation_id is None
    assert worker.next_event(timeout_seconds=0.01) is None
    worker.close()


def test_next_event_rejects_unbounded_or_invalid_timeout():
    worker = make_worker()
    with pytest.raises(ValueError, match="timeout_seconds"):
        worker.next_event(timeout_seconds=31)
    with pytest.raises(ValueError, match="timeout_seconds"):
        worker.next_event(timeout_seconds=-1)
    with pytest.raises(ValueError, match="timeout_seconds"):
        worker.next_event(timeout_seconds=True)


def test_critical_event_cannot_claim_replaceable_sample_class_to_avoid_fencing():
    worker = make_worker(EVENT_WORKER)
    worker.start({"protocol": "mqtt"})
    with pytest.raises(NativeWorkerError, match="critical asynchronous event queue overflow"):
        worker.read({"event_count": 300, "event_kind": "fault", "event_class": "sample"})
    assert worker.diagnostics()["process_alive"] is False
    assert worker.diagnostics()["event_overflow_count"] == 1


def test_worker_health_check_uses_bounded_status_ipc():
    worker = make_worker()
    worker.start({"protocol": "modbus-tcp"})
    assert worker.health_check() == {"state": "RUNNING"}
    worker.close()


def test_worker_timeout_records_failure_and_termination_action():
    slow_worker = textwrap.dedent(r"""
        import sys, time
        from datetime import datetime, timezone
        from uuid import uuid4
        from avic_core.drivers.ipc import DriverEnvelope, read_frame, write_frame
        seq = 0
        for request in iter(lambda: read_frame(sys.stdin.buffer), None):
            seq += 1
            if request.kind == "read":
                time.sleep(3)
                continue
            if request.kind == "initialize":
                kind, payload = "initialized", {"protocol":"avic.driver.ipc","version":1,"worker_version":"test"}
            elif request.kind == "configure":
                kind, payload = "configured", {"configured":True}
            else:
                kind, payload = "status", {"state":"RUNNING"}
            response = DriverEnvelope(
                contract=request.contract, version=request.version, message_id=str(uuid4()),
                kind=kind, installation_id=request.installation_id, project_id=request.project_id,
                station_id=request.station_id, driver_instance_id=request.driver_instance_id,
                worker_id=request.worker_id, generation=request.generation, sequence=seq,
                sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
                correlation_id=request.message_id, payload=payload,
            )
            write_frame(sys.stdout.buffer, response)
    """)
    # Process startup is not the timeout under test: Windows runners can
    # legitimately need more than 200 ms to launch Python. Start with a
    # bounded but startup-safe deadline, then tighten it for the stalled read.
    worker = make_worker(slow_worker, timeout=5.0)
    worker.start({"protocol": "modbus-tcp"})
    worker.timeout_seconds = 0.2
    with pytest.raises(NativeWorkerError, match="timed out"):
        worker.read({"protocol": "modbus-tcp"})
    diagnostics = worker.diagnostics()
    assert diagnostics["failure_reason"] == "request timeout: read"
    assert diagnostics["termination_action"] in {"terminate", "kill", "already_exited"}
    assert diagnostics["process_alive"] is False


def test_worker_stalled_stdin_write_is_bounded_and_process_is_terminated():
    stalled_worker = textwrap.dedent(r"""
        import sys, time
        from datetime import datetime, timezone
        from uuid import uuid4
        from avic_core.drivers.ipc import DriverEnvelope, read_frame, write_frame
        request = read_frame(sys.stdin.buffer)
        response = DriverEnvelope(
            contract=request.contract, version=request.version, message_id=str(uuid4()),
            kind="initialized", installation_id=request.installation_id,
            project_id=request.project_id, station_id=request.station_id,
            driver_instance_id=request.driver_instance_id, worker_id=request.worker_id,
            generation=request.generation, sequence=1,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=request.message_id,
            payload={"protocol":"avic.driver.ipc","version":1,"worker_version":"stalled-stdin"},
        )
        write_frame(sys.stdout.buffer, response)
        # Remain alive but stop reading stdin. The parent's large configure
        # frame must hit the bounded write watchdog rather than block forever.
        time.sleep(30)
    """)
    worker = make_worker(stalled_worker, timeout=1.0)
    with pytest.raises(NativeWorkerError, match="timed out writing IPC request"):
        worker.start({"padding": "x" * 900_000})
    diagnostics = worker.diagnostics()
    assert diagnostics["failure_reason"] == "request write timeout: configure"
    assert diagnostics["process_alive"] is False
    assert diagnostics["termination_action"] in {"terminate", "kill", "already_exited"}
