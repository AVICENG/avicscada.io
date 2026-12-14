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


## 10. Niagara agent/on manager composition connected to Navigator (PR #270)

### Verified source contract

The embedded registry contains five preserved raw Niagara module descriptors and 120 extracted `agent/on` bindings. For BACnet, the exact source records establish:

- `bacnet:BacnetNetwork` → `BacnetDeviceManager` (Workbench) + `BacnetDeviceUxManager` (UX).
- `bacnet:BacnetDeviceFolder` → the same two managers.
- Both bindings retain module ID, Niagara module version, manager/class name, source path/blob SHA and original Niagara permission metadata.

### Implemented connection

- Rust `TreeNode` includes an optional exact Niagara component type ID and a list of source-derived manager registrations.
- BACnet Station projection resolves the two types through `NiagaraAgentRegistry`; it does not infer a type from display names.
- The HTML5 Inspector renders those registrations and their provenance for the selected node.
- Regression tests assert composition on both BACnet Network and Device Folder nodes, including both Workbench and UX contributions.

### Strict limits

- A Niagara manager registration is not itself an AVIC action implementation. XML does not disclose method semantics; therefore no menu command is fabricated from a class name.
- `requiredPermissions` remains source metadata, not an AVIC RBAC grant. Any future command must pass an independent AVIC authorization decision and audit path.
- This wiring currently covers the exact BACnet Network and Device Folder targets present in the embedded raw-XML corpus. It does not claim that BACnet point/config/export managers are connected to corresponding Station objects, nor that SNMP/Modbus manager mappings have been fully recovered and integrated.
- Current CI for the latest source commit is queued. Formatting, Rust tests/Clippy, HTML5 checks and Architecture Gate remain **PENDING** until their exact-head conclusions are visible.

**Readiness effect:** no percentage increase. The work closes one concrete source-to-Rust-to-HTML metadata integration gap; functional Niagara manager actions, editors and permission-enforced operations remain open work.


## 11. Niagara BACnet Point Manager composition (PR #270)

- Для физических Point, принадлежащих Driver с manifest protocol `bacnet`, Station projection назначает точный Niagara component type `bacnet:BacnetPointDeviceExt`.
- Embedded registry добавляет к Point node оба XML-регистрационных вклада: `BacnetPointManager` из `bacnet-wb` и `BacnetPointUxManager` из `bacnet-ux`.
- Virtual и FBD-derived points остаются без BACnet component type; они не получают протокольные manager registrations.
- Regression test проверяет точный component type, оба manager name и происхождение из двух XML descriptor files.
- Это подключает manager metadata к существующим каноническим physical Point nodes, но не реализует BACnet Object/property schema, typed binding parser, editor semantics, discovery/configuration operations, AVIC RBAC commands или BACnetPointFolder creation. Эти части остаются GAP; XML registration не трактуется как executable action.
- Проверки exact HEAD `99bfec205806284889aed7e06df7a8c4434ed389` пока отсутствуют; readiness не повышается.


## 12. BACnet Device extensions and Point Folder targets corrected against Niagara XML

- Corrected the component target placement: `BacnetPointDeviceExt` and `BacnetConfigDeviceExt` are attached to the physical Device node, not to each AVIC Point.
- The driver's existing `BacnetDeviceFolder` also carries the separate `BacnetConfigFolder` registration.
- A structural `PointsFolder` is projected under a physical device when it has points; its Niagara type is `bacnet:BacnetPointFolder`. Physical AVIC Point nodes remain children of that folder and do not falsely claim the device-extension component type.
- TreeNode now preserves all exact Niagara extension type IDs on one component. This is necessary because one Niagara device may compose multiple extensions; the previous singular field remains as a compatibility/primary-type projection.
- Registry contributions are accumulated and de-duplicated by stable binding ID instead of overwriting earlier manager registrations when multiple extension types are attached.
- HTML5 Inspector displays the complete composed type list and manager provenance.
- Regression assertions cover Device, Config Folder, Point Folder and plain Point boundaries. This is still metadata composition, not yet implementation of Niagara manager operations, editors, BACnet object model, or AVIC RBAC actions.
- Exact HEAD CI is pending; readiness remains unchanged.


## 13. Station History and Schedule canonical configuration contracts

Added Rust module `station_service_model.rs` and exported it from the Engineering Core crate.

### History contract
- Stable service ID/name/revision and explicit canonical `source_point_id`.
- Sampling is explicit: OnChange with exact decimal deadband, or Periodic with nonzero interval in milliseconds.
- Retention is explicit: Forever, positive MaxRecords, or positive MaxAge seconds.
- History references must resolve to a Point in the same Station. FBD-derived outputs are not silently treated as physical/virtual acquisition sources.

### Schedule contract
- Stable service identity, IANA timezone string, enabled flag and one-or-more canonical target Point IDs.
- Weekly periods use Monday=0 through Sunday=6 and minute-of-day boundaries; invalid days, empty/duplicate day lists, zero-length/out-of-range intervals and overlapping periods are rejected.
- Targets must have write access. Every period value is checked against every target's canonical scalar type. Decimal values use coefficient/scale representation, not binary floating point.

### Boundaries and gaps
- The document is a separate Station-scoped configuration resource to avoid silently breaking the existing Station schema. It is not yet attached to the durable Station aggregate/store or exposed in Navigator.
- No history sampler, WAL/archive, schedule evaluator, timezone database resolution, exception calendar, command authorization, AVIC RBAC or physical write has been implemented by this contract.
- This is a Rust configuration/validation foundation only; no runtime readiness increase until persistence, tree projection, runtime integration and CI are verified.


## 14. Транзакционное хранение Station History / Schedule

History/Schedule конфигурация подключена к существующему `TransactionalEngineeringStore`, а не вынесена в параллельную базу:
- `EngineeringConfigurationSnapshot.station_services` содержит Station-scoped документы с явными Project/Application/Station IDs.
- Каждый документ хранится отдельным manifest resource `station-services.<project>.<application>.<station>` и коммитится тем же immutable generation pointer, что Project, Station, Points, FBD bindings и protocol profiles.
- Encode и Decode повторно валидируют ресурс относительно канонического Station document; неизвестная точка или несоответствие scope блокирует commit/load.
- `save_station_services` выполняет generation CAS + service revision CAS и не изменяет structural Station revision: это отдельный Station-owned config resource, а не изменение списка Devices/Points.
- Тестовый сценарий покрывает commit → reopen → revision update и отказ stale generation; отдельный сценарий подтверждает, что неизвестная History Point reference блокирует всю новую generation.

**Ограничение:** отдельные ресурсы пока не проецируются в Navigator/Inspector и не имеют runtime acquisition/archive, schedule evaluator, calendar/DST, command execution или AVIC RBAC flow. Это persisted configuration foundation, не готовые Niagara History/Schedule функции.
