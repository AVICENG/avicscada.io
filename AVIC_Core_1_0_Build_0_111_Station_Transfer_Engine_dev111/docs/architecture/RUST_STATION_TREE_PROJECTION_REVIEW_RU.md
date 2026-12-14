# Архитектурная сверка — Rust Station Tree Projection

Статус: **SPECIFIED / IMPLEMENTED; TESTED ожидает CI; ACCEPTED — нет**  
Область: Rust Engineering Core, read-only Project/Station Tree projection.

## Нормативные основания

- `docs/architecture/ADR_PROTOCOL_DRIVERS_C_WORKERS_ONLY_RU.md` — драйверы остаются отдельными C Workers; этот слой не запускает и не управляет ими.
- `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md` — Rust Engineering Core владеет инженерной моделью; Station Runtime владеет live Point/Signal state, FBD Scheduler и Command Engine; Control Plane отделён от Data Plane.
- `docs/architecture/WORKER_DATA_PLANE_V1_RU.md` — C Worker → Rust Station Runtime telemetry channel не затрагивается.

## Границы реализации

1. Tree строится только из валидированных Project и Station configuration resources.
2. Station, Network, Driver Instance, Device и Point имеют канонические ID. Display name и порядок не являются идентичностью.
3. Physical Point имеет typed owner на Network/Driver/Device. Virtual и FBD-derived Points представлены отдельными навигационными views, но не дублируются.
4. Discovery observations остаются отдельными preview items в Discovery Inbox; они не создают configured Device и не становятся частью оборудования без отдельной acceptance-команды.
5. Tree не хранит и не передаёт live value, quality, freshness, connection state, diagnostics или command outcome.
6. Tree не является command path, deployment path, Worker lifecycle manager или telemetry proxy.
7. Python Engineering Tree не мигрируется и не является альтернативным источником истины.

## Применимость runtime-контролей

OWN/Authority/Lease, Artifact Generation, process fencing, IPC framing, telemetry backpressure, WAL, command outcome, cold-start/rollback, KNX containment и runtime quality/alarm suppression проверены на применимость. Они **не меняются этим read-only PR**; поэтому их acceptance tests не могут быть засчитаны этим изменением.

## Проверки

- Добавлены Rust unit tests для persisted topology, canonical Point identity, discovery separation, FBD placement, stale Application revision, search и breadcrumbs.
- На момент создания этой записи локальные `cargo fmt`, `cargo test` и `cargo clippy` не запускались.
- Exact-head Architecture Gate ранее завершился failure из-за отсутствующих обязательных секций и checklist в PR body. Это исправляется в описании PR; failure не является Rust compile/test result.
- Windows/Linux Engineering Core CI должен выполнить fmt, all-target tests и Clippy. До успешного exact-head результата статус TESTED не повышается.

## 9. Уточнение протокольной иерархии Navigator (PR #270)

В Station Navigator общий ресурс `Network` используется как внутренняя транспортная/конфигурационная группировка и не добавляется дополнительным уровнем между `Station → Networks` и протокольной сетью. Стабильные идентификаторы продолжают включать network ID, поэтому изменение видимого родителя не меняет каноническую идентичность Driver и Device.

Текущая проверенная проекция:
- BACnet manifest → `BacnetNetwork` непосредственно под `Station/Networks` → `BacnetDeviceFolder` → физические Device; канонический Device ID не зависит от folder path.
- Modbus manifest → `ModbusNetwork` непосредственно под `Station/Networks`; сохранённый Modbus profile содержит Client Poll Groups, Server Register Ranges либо Async Network → Devices.
- SNMP manifest → `SnmpNetwork` непосредственно под `Station/Networks` → `SnmpDeviceFolder` → profile target devices; SNMP Profile является отдельным дочерним конфигурационным объектом сети с Point Bindings, Tables, Trap и Export.

Это частичная типизированная проекция, а не полная Niagara parity. В частности, BACnet Object hierarchy/typed object properties, точные Workbench Manager actions/editors, полный net-rt network-port/link-layer model, SNMP manager permission matrix и все Modbus manager/editor flows ещё не реализованы. До появления этих моделей и проверок нельзя повышать readiness до ACCEPTED.
