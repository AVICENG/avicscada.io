# Modbus / BACnet XML → AVIC cross-check

Дата проверки: 2026-12-14  
Проверяемая ветка: `fix/niagara-web-pages-station-tree-validation-v2`  
Точный HEAD исходной сверки: `b0c14727e03db80eba15bc8c77d77c79b41cc420` (см. актуальный checkpoint в разделе 8)  
База сравнения: пользовательские Niagara 4.7 XML/восстановленные descriptor сведения, `NIAGARA_REFERENCE_RU.md`, `NIAGARA_MODULE_DEPENDENCY_REGISTRY_RU.md`, текущие Rust/C исходники и CI contracts.

## 1. Результат в двух строках

AVIC уже имеет общую каноническую форму Station → Network → Driver → Device → Point, отдельные C executable profiles для Modbus TCP и RTU, BACnet/IP C worker, а также отдельные Rust Modbus/BACnet point-binding contracts. Но это пока не эквивалент Niagara XML-моделям: Station model остаётся protocol-generic, Niagara Client/Server/Gateway/Slave/Async object families и их manager bindings не представлены как полные typed Rust resources + contextual HTML5 managers. BACnet runtime также реализован только частично относительно богатого BACnet RT descriptor.

**Readiness не повышается:** это cross-check источников и кода, не acceptance.

## 2. Источники и достоверность

- Raw BACnet XML в репозитории: `bacnet-rt.xml`, `bacnet-ux.xml`, `bacnet-wb.xml` (Tridium 4.7.110.26/4.7.110.32).
- Modbus Core/TCP/Slave/Async XML были предоставлены пользователем в прежних сообщениях; их восстановленные типы, зависимости и manager mappings описаны в `NIAGARA_REFERENCE_RU.md` и registry. В `source-descriptors` отдельные полные raw Modbus XML пока не перечислены. Не выдавать summary за raw XML archive.
- BACnet OWS/AWS профили присутствуют в восстановленном reference, но отдельные raw descriptors OWS/AWS не входят в перечисленные три сохранённых BACnet XML.
- Текущий код проверен на PR #270 HEAD выше; main и PR branch не смешивать.

## 3. Modbus: XML contract ↔ AVIC

### 3.1 Niagara XML contract

| Niagara profile | Подтверждённая модель / Workbench связь |
|---|---|
| `modbusCore-rt` | Общие `ModbusNetwork`, `ModbusDevice`, `ModbusConfig`, `FlexAddress`; enums address/data/register/status; typed Boolean/Numeric/String/EnumBits/RegisterBit proxy extensions. Client: `ModbusClientNetwork/Device/PollGroup`, `DevicePollConfigTable/Entry`, preset coil/register, typed client proxy, `ModbusClientPointDeviceExt/Folder`. Server: `ModbusServerNetwork/Device`, `ModbusRegisterRangeTable/Entry`, server point containers/proxies. ModulePart: `modbusCore-wb`. |
| `modbusCore-wb` | `FlexAddressFE` → `FlexAddress` (read permission); `ModbusClientPointManager` → Client point containers; `ModbusServerPointManager` → Server point containers (оба read permission); common `ModbusDeviceManager` / `ModbusPointManager` types. |
| `modbusTcp-rt` | Отдельная TCP family: `ModbusTcpNetwork/Device/DeviceFolder`; Gateway family: `ModbusTcpGateway/GatewayDevice/GatewayDeviceFolder`; `SocketStatusEnum`; modulePart `modbusTcp-wb`. |
| `modbusTcp-wb` | `ModbusTcpDeviceManager` на TCP Network/DeviceFolder и `ModbusTcpGatewayDeviceManager` на Gateway/GatewayDeviceFolder; `requiredPermissions="r"`. |
| `modbusTcpSlave-rt/wb` | Отдельные `ModbusTcpSlaveNetwork/Device/DeviceFolder` и `ModbusTcpSlaveDeviceManager` на Network/Folder, read permission. Не сливать с Core Server или обычным TCP profile только по названию. |
| `modbusSlave-rt/wb` | Отдельные `ModbusSlaveNetwork/Device/DeviceFolder` и `ModbusSlaveDeviceManager` на Network/Folder, read permission. XML не доказывает тождество с Core Server. |
| `modbusAsync-rt/wb` | Отдельные `ModbusAsyncNetwork/Device/DeviceFolder`, общий Core dependency; `ModbusAsyncDeviceManager` на Network/Folder, read permission. Само имя Async не доказывает TCP или RTU transport. |

Niagara `basicDriver-rt` — dependency/legacy implementation detail; AVIC не переносит его в Rust runtime.

### 3.2 Что реально есть в AVIC на проверенном HEAD

- `station_model.rs`: generic `DriverManifest` (protocol string + supported transports), `Network`, `DriverInstance`, `TransportBinding`, `Device`, canonical `Point`. `PointOwner::Physical` связывает Point с Network/Driver/Device и source binding. Это правильная основа общего дерева, но не полноценные typed Niagara Modbus profiles.
- `modbus_mapping_contract.rs`: отдельный Rust mapping contract с RegisterSpace (Coil/DiscreteInput/HoldingRegister/InputRegister), Function Code 1–4, Unit ID, canonical zero-based PDU address, Bool/U16/I16/U32/I32/F32/U64/I64/F64, byte/word order, bit slices, scale/offset, poll rate и overlap validation.
- `native-workers/c-worker/src/main.c` + CMake: отдельные executable `avic-modbus-tcp-c-worker` и `avic-modbus-rtu-c-worker`, один общий C source с compile-time transport fence. TCP и RTU профили проверяют несовпадающий transport/config. RTU serial implementation требует inherited Supervisor-owned handle; не должен самостоятельно открывать COM path.
- Worker path read-only: чтение coil/discrete/input/holding registers, bounded unit-id allowlist, point-binding telemetry; writes fail closed. Shared mapping contract прямо не исполняет polling и не разрешает physical writes.
- Есть deterministic Modbus TCP simulator. Simulator и Rust admission-gate test не являются доказательством реального Modbus Worker → Station Runtime read path; admission test прямо использует inert test executable и проверяет fail-closed dispatch.

### 3.3 Modbus gap verdict

1. **Есть база протокола и транспортов**, но XML Client/Server separation ещё не полностью отражена в typed Station model.
2. **Нет доказанной реализации Client PollGroup / DevicePollConfigTable / preset registers** как persisted Rust resources и scheduler configuration.
3. **Нет доказанного Core Server register-range publishing** с typed ranges, collision policy, memory image consistency, per-range authorization/audit.
4. **Нет отдельных typed Navigator families и contextual managers** для TCP Gateway, TCP Slave, Slave, Async и Client/Server point folders, соответствующих XML `agent/on` bindings.
5. TCP/RTU worker C implementation есть; это не доказывает все Niagara profile semantics. Не классифицировать Async как TCP/RTU без отдельного source contract.

## 4. BACnet: XML contract ↔ AVIC

### 4.1 Niagara XML contract

`bacnet-rt` declares:
- Stack: `BacnetStack`, Client/Server/Transport/Network layers.
- Link layers: IP, Ethernet, MS/TP; BDT/FDT, foreign-device registration, router/network-port types.
- Tree: `BacnetNetwork`, `BacnetDevice`, `BacnetDeviceFolder`, `BacnetObject`.
- Jobs/config: Who-Is/I-Am discovery, device/point/schedule/Trend Log discovery, Change Device ID, Time Sync, schedule import/export, ReadFile/WriteFile.
- Object/property/value types: Analog/Binary/Multistate, Calendar, Event Enrollment, File, Group, Loop, Notification Class, Program, Schedule, Trend Log/Trend Log Multiple, property refs/values, priority arrays, event/fault and device status enums.
- Point integration: `BacnetProxyExt`, typed Boolean/Numeric/Enum/String proxies, point containers, tuning policy.
- Runtime surfaces: polling/multipoll, worker pool, COV worker, poll order, priority-array detector; history/trend and alarm/event source types.
- Dependencies include `history-rt`, `schedule-rt`, `alarm-rt`, `serial-rt`, `platSerial-rt`, `platMstp-rt`, `platBacnet-rt` plus shared driver/runtime services; moduleParts `bacnet-wb` and `bacnet-ux`.

`bacnet-ux` declares:
- `BacnetConfigUxManager` → ConfigDeviceExt/ConfigFolder.
- `BacnetDeviceUxManager` → BacnetNetwork/DeviceFolder.
- `BacnetPointUxManager` → BacnetPointDeviceExt/PointFolder.

`bacnet-wb` declares Workbench agents (all `requiredPermissions="W"`): ConfigManager, DeviceManager, PointManager, NiagaraLogExportManager, FileExportManager, ExportManager, SvoSubordinateManager, HistoryImportManager, TrendMultipleView, BDT Manager, FDT Manager, ScheduleExportManager and ScheduleImportManager. It also declares typed field editors for BACnet addresses, Any, binary PV, bit strings, date/time, object IDs, priority values, recipients, scale, time stamps, unsigned values, discovery networks, writable slots, file/history views.

These Niagara permission labels are evidence for the original Workbench agents, not an AVIC role mapping. AVIC must authorize each Rust command by capability and scope.

### 4.2 What really exists in AVIC on this HEAD

- `native-workers/bacnet-c-worker`: BACnet/IP build (BIP enabled; MS/TP disabled in this executable), bounded Who-Is/I-Am discovery, ReadProperty request/response correlation and typed value decoding, strict IPC/config, READY/heartbeat/STOP protocol and Data Plane publisher components. Current C slice is read/discovery-focused; write operations remain fail-closed.
- `native-workers/bacnet-mstp-c-worker`: separate target has configuration/frame/FSM building blocks and tests, but its `main.c` explicitly exits 78 with “not operational”; operational token/FSM/APDU loop, approved upstream FSM/port, RS-485 HAL and full Supervisor serial lease path are not accepted.
- Rust Station tree uses generic Station/Network/Driver/Device/Point resources. The current model does not yet encode BACnet Object hierarchy, BACnet point folders/extensions, link-layer configuration, BDT/FDT/router, discovery jobs, COV subscription state, tuning policy, history/alarm/schedule object families as a full typed persisted contract.
- No verified HTML5 contextual BACnet Config/Device/Point managers or typed BACnet field editors equivalent to `bacnet-ux`/`bacnet-wb` agents have been demonstrated.
- OWS/AWS remain separate Niagara profile families over common BACnet foundation. Do not silently represent them as the same `BacnetNetwork`; no full OWS/AWS AVIC profile acceptance is established by this cross-check.

### 4.3 BACnet gap verdict

1. BACnet/IP discovery + ReadProperty is a real protocol slice, not full Niagara BACnet runtime parity.
2. BACnet MS/TP is not operational yet; do not mark it as a working driver.
3. COV lifecycle, full object/property catalog, write/priority-array command flow, schedules, Trend Logs/history, alarms/events, BDT/FDT, routing, file transfer, time sync and object create/delete remain separate feature gates.
4. BACnet contextual managers and typed Property Sheet editors must be implemented in the shared HTML5 Workbench and backed by Rust services; do not create a second BACnet UI shell.
5. OWS and AWS need separate profile/resource contracts; common BACnet stack types are reusable, profile-specific nodes and actions are not to be collapsed.

## 5. Required implementation order

1. Extend Rust driver catalog with explicit versioned protocol profile IDs and typed profile config schemas. Keep common Station/Network/Driver/Device/Point identity canonical.
2. Modbus Core: persisted Client/Server role, typed FlexAddress, typed proxy mapping, Client PollGroup and poll configuration; separate Server register ranges and publication policy.
3. Modbus profile resources: standard TCP, Gateway, TCP Slave, Slave, Async; each profile gets exact tree kind, property schema, allowed operations, worker profile mapping and tests. Do not infer Async transport.
4. BACnet Core: typed link-layer config (IP/Ethernet/MS/TP), Network/Device/Object and point proxy/tuning models; bounded discovery jobs and object/property references.
5. BACnet runtime slices: COV/poll state, quality mapping, command path via Rust Command Engine, history/trend, alarm/event, schedule, BDT/FDT/router, file/time operations with permissions/audit.
6. BACnet profile families OWS/AWS with distinct typed resources and manager contexts; preserve their dependencies and do not collapse into generic BACnet.
7. HTML5 shared Workbench contextual managers + typed Property Sheet field editors, driven from Rust capability/API metadata. No mock-only actions.
8. Add exact XML-to-code contract tests: every XML type, dependency edge, modulePart, agent `on` mapping and permission declaration must map to a typed owner or an explicit `reference-only / not implemented` state. CI must prevent silent loss.

## 6. Non-negotiable architecture boundaries

- C workers perform protocol I/O only; Rust owns canonical model, validation, scheduling, Point Runtime, commands, history, alarms, deployment and worker lifecycle.
- All worker starts/stops, identity, serial lease, generation fencing and reap are owned by Rust Supervisor.
- No direct browser-to-device protocol sockets; HTML5 talks only to versioned Rust APIs.
- Point identity is canonical and shared by driver, FBD and graphics; no duplicate points.
- Read-only discovery/telemetry must not imply write permission. Every write goes through Rust Command Engine, RBAC, arbitration/interlocks, fencing and audit.
- No Python runtime/UI/worker path.

## 7. First implementation slice (2026-12-14)

Added `avic-engineering-core::modbus_profile_contract`:
- Typed profile discriminator: Client, Server, TCP Device, TCP Gateway, TCP Slave, Slave, Async.
- Client Poll Groups hold stable canonical Point ID references and polling cadence; they do not execute polling.
- Server Register Ranges validate Unit ID, register space, address bounds, protocol maximum range length and overlap; they do not publish registers.
- Every profile is revisioned and bound to an exact Driver ID/revision and Modbus manifest.
- Client point references must resolve to canonical physical Points owned by that Driver. Server references resolve to existing canonical Station Points and do not duplicate them.
- TCP-specific profiles require an IP Driver binding. Generic Slave transport remains explicit in Driver configuration. Async deliberately does not infer a transport.
- Unit tests cover canonical Point references, foreign/non-physical Client Point rejection, overlapping Server ranges, Async transport neutrality and TCP Slave transport shape.

Commits:
- `f5e579294ea45be64dfd9585113359dda3dcfa02` — add typed profile contract and tests.
- `151a80c885a4952225f4fe716322c81146006318` — register the module in Engineering Core.
- `473fa6113c354eeb1c1f611d05fa46752242d612` — fix owner semantics and checked range iteration.

**Not yet complete:** the profile document is not yet a resource in `EngineeringConfigurationSnapshot` / `TransactionManifest`; no production API or HTML5 contextual manager consumes it yet; Poll Group scheduler and Server register image are not implemented. Do not mark the Niagara Modbus profile families implemented or increase readiness until durable transaction integration, API/tree projection, editor operations and tests are complete.


## 8. Актуальный checkpoint реализации (2026-12-14)

Проверяемая ветка остаётся `fix/niagara-web-pages-station-tree-validation-v2`. Последний зафиксированный кодовый HEAD на момент записи: `cd420bdb8c632b8f771893da36c4329b7317fcc3`.

### Modbus — следующий слой после исходного contract

В дополнение к первому slice выше в код добавлено:
- `ModbusDriverProfileDocument` включён в `EngineeringConfigurationSnapshot` и транзакционный resource manifest; документ проходит проверку Station/Driver/revision/profile перед записью.
- Decode/encode восстанавливают profile resources из durable snapshot; добавлены round-trip и revision rejection tests.
- Station Navigator строит persisted hierarchy под соответствующим Driver: Modbus Profile → Poll Groups → Poll Group для Client и Modbus Profile → Register Ranges → Register Range для Server.
- Search и breadcrumbs учитывают эти узлы; HTML5 Navigator получил отдельные kind/icon mappings.
- Это пока **не** означает, что Poll Groups исполняются Rust Scheduler, что Server публикует register image, или что физические Modbus writes разрешены. Контекстный HTML5 редактор, versioned mutation API/CAS flow и worker-to-Station Runtime polling path ещё не подтверждены как завершённые.

### BACnet — отдельная обязательная ветка, не заменяется Modbus

По текущему исходному контракту остаются обязательными:
- typed BACnet link layer: IP / Ethernet / MS/TP, с раздельной конфигурацией и проверкой транспорта;
- Station resources: BacnetNetwork → BacnetDevice/DeviceFolder → BacnetObject, typed object/property refs, proxy extensions и tuning;
- discovery jobs Who-Is/I-Am и device/point discovery как Rust-owned durable jobs, а не только C worker scan;
- BACnet/IP, MS/TP, OWS и AWS остаются отдельными runtime/profile gates; OWS/AWS нельзя свести к одному generic BACnet profile;
- COV, polling, quality, priority arrays и writes должны пройти через Rust Point Runtime / Command Engine / RBAC / arbitration / audit; history, alarms/events, schedules, BDT/FDT, router, file и time operations — отдельные проверяемые контракты;
- HTML5 Config/Device/Point managers и typed field editors должны работать через те же versioned Rust APIs и общий Workbench Property Sheet.

### Проверка CI на checkpoint

На предыдущем HEAD `e3f454317895c9ad706bbc912204a990f70c3a42` CI выявил синтаксическую ошибку в границе тестового модуля `station_tree_api.rs` (пропущено объявление функции projection). Она исправлена в `b2a38dbed76c4195a9bd3dbe8fb7b72f6ca44148`. Следующая проверка выявила rustfmt diffs в tree service/API/store; исправления внесены последовательными коммитами, последний из которых на момент checkpoint — `cd420bdb8c632b8f771893da36c4329b7317fcc3`.

CI на последнем HEAD повторно запущен для BACnet/IP, Modbus TCP/RTU, Rust Supervisor, HTML5 Tree и архитектурного gate. На момент записи результаты ещё выполняются; поэтому этот checkpoint **не объявляет PASS** и не повышает readiness. BACnet/IP workflow включает Linux/Windows build, Rust Supervisor verification и discovery against pinned BACnet simulator. MS/TP остаётся отдельным неоперационным gap, пока не будет полного serial lease + worker lifecycle acceptance.


## 9. SNMP — обязательный Niagara XML профиль (восстановлено из сообщений пользователя)

SNMP является отдельной частью Niagara reference contract. Его нельзя потерять за BACnet и Modbus и нельзя свести к generic TCP driver.

### 9.1 Подтверждённые XML descriptors

Пользователь присылал полные XML:
- `snmp-wb` — Niagara Workbench module, Niagara 4.7.110.32, runtimeProfile `wb`.
- `snmpMigrator-wb` — Workbench migration module.

Архивное ограничение: эти два XML были в сообщениях пользователя и извлечены в реестр/сверку, но не входят в пять raw XML payload, физически сохранённых в `source-descriptors`. Не утверждать, что исходные полные XML уже лежат в Git.

Для `snmp-wb` восстановлены зависимости, включая `snmp-rt`, `driver-wb`, `driver-rt`, `workbench-wb`, `serial-rt`, `net-rt`, `web-rt`, `baja` и другие Niagara platform modules. В XML присутствуют station / all / workbench permission profiles; среди разрешений встречаются logging/file, Niagara sockets, runtime/property/logging и environment access. При переносе permissions должны быть разобраны по точным XML entries, а не превращены в общий административный bypass.

### 9.2 Workbench managers и UI types, извлечённые из snmp-wb

Подтверждённые manager/type mappings:
- `SnmpDeviceManager` → `SnmpNetwork`, `SnmpDeviceFolder`.
- `SnmpPointManager` → `SnmpPointDeviceExt`, `SnmpPointFolder`.
- `SnmpObjectManager` → `SnmpObjectDeviceExt`.
- `SnmpTableManager` → `SnmpTable`.
- `SnmpAgentPointManager` → `SnmpAgentPointDeviceExt`, `SnmpAgentPointFolder`.
- `SnmpTrapManager` → `SnmpAlarmDeviceExt`.
- `SnmpExportManager` → `SnmpExportTable`, `SnmpExportFolder`.
- `SnmpMgrTable`, `SnmpPointMgrTable`.
- `SnmpLocalDeviceMenuAgent` → `SnmpAgent`.
- Editor/config helper types: `SnmpAgentDefaultValuePlugin`, `NetworkManagerConfigurationPlugin`, `MibListDialog`, `MibPathDialog`, `SnmpAutoMibOptions`.

Это не просто перечень иконок: менеджеры задают ожидаемые операции и контекстные редакторы Station Tree. HTML5 должен предоставить рабочие Config/Device/Point/Object/Table/Agent/Trap/Export managers через Rust APIs и общий Property Sheet.

### 9.3 Migration module

`snmpMigrator-wb` зависит от `snmp-rt`, `snmp-wb`, `migration-rt`, `converters-rt` и объявляет `SnmpNetworkConverter`. Это отдельный migration adapter, не runtime driver и не новый сетевой профиль. AVIC migration должен быть явным, версионированным и проверяемым; нельзя смешивать его с normal station startup.

### 9.4 Требуемая AVIC архитектура SNMP

SNMP добавить в ту же canonical line:
- Rust-owned typed SNMP profile/configuration, network/device/agent/object/table/point/alarm-trap/export resources, versioned persistence and validation;
- C worker(s) только для protocol I/O, supervised Rust lifecycle, без владения Station model/WAL/history;
- Rust-owned discovery, MIB/object mapping, polling, point quality, trap/event ingestion, command authorization and audit;
- HTML5 Station Navigator + contextual managers/editors для Device, Point, Object, Table, Agent, Trap и Export;
- SNMP permissions переводятся в AVIC RBAC capabilities по минимальным правам; ни Niagara Java permission profile, ни SNMP community/credential не становятся hard-coded bypass;
- migration converter — отдельный импортный pipeline с отчётом и валидацией.

### 9.5 Текущий статус и границы доказательств

В проверенных Modbus/BACnet slices текущего PR #270 SNMP runtime profile, persisted typed SNMP resources, C SNMP worker, Station Tree projection и HTML5 managers не подтверждены. Поэтому SNMP readiness не повышается и не заявляется как реализованный. Полный `snmp-rt` raw descriptor body не подтверждён в сохранённом XML corpus; пока не подменять его предположениями. Следующий XML audit должен извлечь точные runtime types/dependencies/permissions из исходного `snmp-rt` descriptor, после чего строить typed Rust model и UI contract.


### 9.6 Первый Rust contract slice

В PR добавлен модуль `avic-engineering-core/src/snmp_profile_contract.rs` и зарегистрирован в crate:
- versioned `SnmpDriverProfileDocument`;
- SNMP v1 / v2c / v3 target settings;
- v3 security level и только opaque SecretStore references (секреты не сериализуются в engineering document);
- OID point bindings с проверкой numeric OID, poll interval и canonical Point ownership;
- table roots/index/columns;
- trap listener/source device references;
- export table references;
- проверка Driver manifest protocol, driver revision, Station/Project identity и ограничений размеров.

Это **только типизированный contract + unit tests**, не persisted transaction resource, не Station Tree projection и не работающий SNMP runtime. Следующий шаг — включить документ в transactional snapshot/CAS и вывести его в Navigator; после этого сделать HTML5 managers. До прохождения Rust CI этот код не получает readiness credit.


## 10. Niagara agent/on bindings: source registry and Rust resolver

Проверка каталога descriptor extraction выявила важную связь, которую прежняя модель дерева не представляла: Niagara UI extensions привязаны к **типам компонентов**, а не к заранее выбранному TreeNodeKind. Одна привязка может обслуживать несколько типов, и один тип может получать несколько менеджеров из разных модулей.

### 10.1 Данные источника

На основе docs/niagara-workbench/niagara-module-descriptor-catalog.json создан встроенный Rust catalog:
- 5 модулей с raw XML provenance: baja, bajaui-wb, bacnet-rt, bacnet-ux, bacnet-wb;
- 120 извлечённых agent/on bindings;
- для каждого binding сохранены module/profile version, XML path/blob SHA, class name, все target component types и исходный requiredPermissions;
- источник и SHA каталога зафиксированы внутри embedded JSON.

Каталог намеренно не расширяет raw coverage: SNMP и Modbus mappings, восстановленные из пользовательских XML в прежних сообщениях, не выдаются за raw XML и не добавлены в этот embedded raw catalog. Для них требуется отдельный evidence class и явная provenance.

### 10.2 Реализация

Добавлен avic-engineering-core/src/niagara_agent_registry.rs:
- индексирует agent/on bindings по qualified component type ID;
- поддерживает many-to-many: один manager → несколько типов; один тип → несколько managers из нескольких модулей;
- сохраняет исходные Niagara permissions только как provenance;
- authorized_for_target требует отдельное решение AVIC authorization для каждого кандидата; Niagara W не трактуется как AVIC RBAC grant;
- неизвестный component type возвращает пустой набор, synthetic manager не создаётся.

Добавлены тесты:
- BACnet Network получает оба bindings: bacnet-wb::BacnetDeviceManager и bacnet-ux::BacnetDeviceUxManager;
- BacnetDeviceManager доступен на обоих XML target types: BacnetNetwork и BacnetDeviceFolder;
- BACnet Export Folder агрегирует все четыре manager contributions;
- отсутствие AVIC authorization закрывает выдачу кандидатов;
- неизвестный тип не получает выдуманные extensions.

### 10.3 Точная граница текущего шага

Это первый source-driven registry/resolver slice, а не завершённая интеграция дерева:
- TreeNode пока не несёт canonical qualified component type ID;
- Station Tree projection пока не вызывает resolver;
- HTML5 context menu / Property Sheet ещё не строятся из resolved bindings;
- classification в runnable commands, views и field editors, AVIC command schemas, RBAC scopes и audit actions остаётся следующим слоем;
- SNMP/Modbus manager mappings должны быть подключены только с соответствующей provenance (raw XML либо recovered user-provided descriptor data).

Текущий code checkpoint: resolver implementation commit f7da2037157c71c709b22c0c48074fec76c59587; полный CI для последующего HEAD должен быть проверен отдельно. Readiness не повышается по факту наличия каталога или resolver tests.


## 8. Navigator projection: проверенная структура и ограничения

Проверка Rust `station_tree_api.rs` и `tree_api.rs` на текущей ветке PR #270:

- Каноническая идентичность остаётся в модели `StationDomainDocument`: `Station → Network → Driver → Device → Point`. Navigator не меняет ID и ownership ради визуальной группировки.
- В видимой навигации технический generic `Network` не создаёт лишний промежуточный узел: protocol Driver отображается непосредственно под `Station → Networks`; исходный Network ID остаётся частью identity path.
- BACnet: protocol node → `Devices` → Device → `Points` → Point. BACnet manager metadata прикрепляется только к доказанным типам: `BacnetNetwork`, `BacnetDeviceFolder`, `BacnetConfigFolder`, device extensions и отдельной структурной `BacnetPointFolder`. AVIC Point не объявляется Niagara extension.
- Modbus: protocol node → typed `ModbusProfile`; Client раскрывает `Poll Groups`, Server — `Register Ranges`, Async — отдельный `ModbusAsyncNetwork → Devices`. TCP/Gateway/TCP Slave/Slave сохраняют отдельные значения профиля; нельзя сливать их по одному generic label.
- SNMP: protocol node → `Device Folder → target devices`; отдельно под profile находятся Point Bindings, Tables, Trap Listener и Export. Target devices не должны переезжать под профиль: они принадлежат Network Device Folder.
- Manager registrations в Inspector — только source metadata. Niagara permissions не являются AVIC RBAC. Пока нет проверенного raw descriptor для семейства/типа, дерево не должно показывать выдуманный manager или активное действие.
- KNXnet/IP присутствует в общей Niagara compliance scope, но в текущей проверенной Rust Station projection нет отдельного KNX typed profile/node/manager binding. Не подменять его generic Driver и не добавлять guessed component IDs. Следующий шаг — связать отдельный typed KNX profile с canonical Network/Driver/Device/Point IDs после проверки его module descriptors и классов.

### Инварианты для дальнейшей реализации

1. Один canonical object ID — один объект в модели; UI folders и protocol profiles являются проекциями/конфигурационными ресурсами, не вторыми копиями Device или Point.
2. Manager resolution выполняется по qualified Niagara component type ID, с many-to-many contributions; не по display name и не по `TreeNodeKind`.
3. Для каждого Manager показываются module/version/source provenance; действия появляются только после реализации AVIC command/API и отдельной RBAC/audit проверки.
4. BACnet, Modbus, SNMP, KNX, M-Bus, MQTT, CCN и прочие семейства остаются отдельными profile families. Общими могут быть Station identity, transport contracts, point binding primitives и UI framework, но не семантика их managers/configuration.
5. Новый тип дерева требует согласованных изменений Rust projection, serialized `TreeNodeKind`, HTML icon/label mapping, Inspector/property sheet, search/breadcrumbs, RU/EN labels и regression tests. Не добавлять тип только в одном слое.
6. Readiness не повышается по наличию узла в Navigator: нужны persisted typed configuration, runtime/worker integration, commands/quality, tests и точный Linux/Windows CI.


## 9. Manager communication boundary in the HTML5 Workbench

Текущая реализация UI на ветке PR:

- Rust tree API передаёт на каждом узле `niagara_extensions` — resolved manager/editor registrations для его qualified Niagara component type.
- Property Sheet показывает список кандидатов: manager name, module/version, Java class/source path и исходное Niagara permission.
- Context menu получает отдельный пункт перехода к регистрации менеджеров на выбранном узле.
- Inspector сохраняет тот же provenance и предупреждение, что registration metadata не означает готовую команду AVIC.

### Обязательный путь выполнения менеджерской операции

`Navigator selection → canonical node ID → qualified component type → Niagara registration resolver → AVIC manager adapter → typed Rust command → AVIC RBAC → audit journal → Station transaction/runtime → result/event → Property Sheet refresh`

Правила:

1. HTML не вызывает Java class и не трактует `class_name` как URL, endpoint или команду.
2. Resolver выдаёт только зарегистрированные для точного component type кандидаты. Список может быть many-to-many: несколько Workbench/UX managers на один тип и один manager на несколько типов.
3. Для каждой поддерживаемой операции нужен явный AVIC adapter с фиксированным `adapter_id`, типизированной схемой аргументов и результата, допустимыми component types и required AVIC capabilities.
4. Adapter обязан повторно разрешить node ID в canonical Station object и проверить generation/revision, чтобы не выполнять операцию на устаревшем selection.
5. Rust выполняет RBAC и scope check до side effect; отказ по умолчанию. Niagara `requiredPermissions` сохраняется только как provenance.
6. Изменяющие операции идут через typed Engineering transaction с idempotency/transaction ID, expected generation/revision и audit. Runtime-команды проходят через Rust Command Engine и Supervisor; C worker не принимает произвольные UI-команды.
7. Результат возвращается как typed result/event с новым generation/revision и quality/runtime state. UI обновляет узел/Property Sheet только по подтверждённому ответу Rust.
8. Если adapter не зарегистрирован или реализация не готова, manager остаётся видимым как source registration, но действие не предлагается. Никаких mock-success и вызовов Tridium Java runtime.

**Статус:** contextual discovery/presentation manager registrations добавлены в Workbench. Исполняемый Manager Adapter Registry и полный invocation endpoint ещё не реализованы; не считать взаимодействие с Java managers завершённым. Следующий этап — добавить Rust adapter registry и typed command envelope, затем подключать профили по одному после проверки их XML и Java implementation.
