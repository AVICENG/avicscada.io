# Niagara behavior conformance for every Rust ↔ C boundary

Статус: **обязательный инженерный gate для всех драйверов AVIC**.  
База: PR #271, ветка `work/bacnet-manager-contracts`.  
Эталон поведения: архив `reference/niagara-materials-archive` (Niagara modules, XML, JAR/classes).  
Реализация: нативный Rust control/model/runtime + C protocol workers. Java не переносится как исполняемый код. Python не является допустимым runtime, bridge, test harness или fallback.

## 1. Правило

Ни один Rust ↔ C интерфейс, драйвер, менеджер или worker не считается завершённым только потому, что его codec компилируется или тестируется изолированно. Для каждого пути необходимо проследить поведение от Niagara reference semantics до C protocol result, через versioned worker contract, Rust validation и canonical Station/Point Runtime, затем до инженерного дерева и UI.

Niagara archive определяет наблюдаемое поведение, типы, свойства, порядок операций, discovery/import lifecycle, manager semantics, диагностику и user-visible состояния. Открытые протокольные стандарты определяют wire-level interoperability и security. При конфликте нельзя копировать закрытую реализацию: фиксируется разница и проектируется независимое AVIC поведение с тем же допустимым внешним контрактом.

## 2. Обязательная цепочка для каждого Rust ↔ C соединения

1. **Niagara reference** — найти соответствующие XML type declarations, module descriptors, JAR/classes behavior и UX/WB manager interactions; сохранить имя модуля, тип, property, алгоритм и sequence как evidence.
2. **Rust contract** — определить canonical typed request/result, identity scope, artifact generation, process epoch, correlation, sequence, timeout/deadline, quality, timestamps, diagnostics и capability. Rust владеет политиками, state и валидацией.
3. **C worker** — реализовать только protocol I/O, codec, transaction correlation, transport state и protocol-specific decoding/encoding. C worker не создаёт AVIC engineering objects, не владеет Point Runtime, historian, alarms, schedules или RBAC.
4. **IPC boundary** — versioned framing, bounded payload, exact message shape, authenticated local peer, expected worker/process identity, generation/epoch fencing, sequence/correlation, backpressure и bounded deadlines.
5. **Rust admission** — проверить worker registration, active binding/lease, project/station/driver/point ownership, type, quality, timestamp, ordering, duplicates и schema version; неизвестные/невалидные данные отклонять, не угадывать.
6. **Canonical runtime** — принять результат через общий Point/Signal Runtime; команды — только через Rust Command Engine, отдельные lease/arbitration/validation/interlock и audit gates.
7. **Manager/tree/UI** — отразить те же Niagara-подобные discovery, candidate inbox, preview/accept, properties, status, diagnostics и command results; не создавать отдельную несвязанную ветку данных.
8. **Conformance tests** — общие golden vectors Rust↔C, negative/fuzz cases, simulator E2E, lifecycle restart/stale-generation tests, Linux + Windows CI. Поведение подтверждается end-to-end, не только unit tests.

## 3. Общие правила поведения

- Путь дерева: Project → Station → Driver Network → Device → Point/Folder; идентичность и parent-child ownership проверяются Rust.
- Discovery создаёт кандидатов с происхождением данных, а не постоянные объекты. Принятие — отдельная инженерная операция с preview, конфликтами, RBAC, лицензией и audit.
- Read result сохраняет typed value, protocol quality/status flags, source timestamp (если устройство его дало), receive timestamp и server timestamp. Время получения не подменяет время источника.
- Ошибка связи не превращает старое значение в GOOD. Сохраняется последнее значение согласно runtime policy, quality становится явной BAD/COMM_LOST/UNCERTAIN, причина видна в diagnostics.
- Polling bounded: per-device fairness, rate limits, request timeout, retry budget/backoff, отсутствие catch-up burst и изоляция неисправного устройства.
- Любая запись — отдельная команда Rust Command Engine. Worker protocol ACK не является физическим readback; неопределённый исход помечается UNCERTAIN, автоматический повтор небезопасной записи запрещён.
- Worker restart создаёт новую process epoch; stale frame/sample/ACK старой epoch отвергается. Artifact generation и process epoch — разные fencing dimensions.
- Секреты не передаются в обычной конфигурации, argv, environment, логах или telemetry payload. Только scoped SecretStore/credential broker delivery.
- Никаких скрытых fallback paths на Java, Python или старый runtime. Если C worker не подключён к общему Rust runtime, capability не объявляется готовой.

## 4. Текущая проверенная картина в коде PR #271

| Соединение / область | Найденная реализация | Niagara-conformance / следующий gate |
|---|---|---|
| Общий Worker Data Plane v1 | Rust `worker_contract.rs`, `worker_payload.rs`, `worker_ingress.rs`; C `avic_worker_data_v1.c`; 108-byte AVWK frame, HELLO/READY/TELEMETRY_BATCH/ACK/NACK | Контракт пока telemetry-only. Физические команды не входят в v1; не трактовать ACK как write/readback. Нужен end-to-end conformance на обоих transport backends. |
| BACnet/IP C → Rust | C telemetry publisher использует AVWK и Rust Station ingress; BACnet-specific bindings несут object type/instance/property/array index | Сверять Device/Point/PropertyInfo, RPM→ReadProperty fallback, typed values, array-index semantics, ReadRange/LogRecord, schedules и manager discovery/import с BACnet XML/JAR evidence. Schedule Import/Export остаётся отдельным незакрытым участком. |
| Modbus TCP/RTU C → Rust | Modbus C telemetry publisher использует общий AVWK publisher; bindings несут unit/function/address; RTU имеет отдельный serial worker path | Сверять device identification, register/coil types, function support, byte/word order, exception/timeout semantics, serial bus ownership/arbitration и manager/tree lifecycle с Modbus Niagara reference и открытой спецификацией. Не переносить BACnet property assumptions в Modbus. |
| SNMP | В `snmp-c-worker/src/main.c` обнаружен отдельный JSON stdin/stdout control loop; poll отвечает `not_ready`, прямо указывает на отсутствие polling task, SNMPv3 security и Station Runtime ingress | **Не подключён к общему AVWK telemetry path**. Требуется перейти на общий Rust-owned worker lifecycle + authenticated data plane; реализовать GET/GETNEXT/GETBULK, request-id correlation, typed OID mapping, quality/timestamps, bounded walk/poll, SNMPv3 SecretStore/authPriv. SET — только через Rust Command Engine. |
| KNXnet/IP | KNX C telemetry publisher использует AVWK и UDS; binding включает group address и DPT | Общий telemetry path подключён. Сверять ETS/group-address import, DPT codecs, tunneling/session lifecycle, read/write authorization и tree managers с Niagara KNX reference; GroupValueWrite только через Command Engine. |
| MQTT | C worker имеет отдельный JSON stdin/stdout protocol, bounded callback queue и writer thread; в `main.c` нет AVWK/UDS publisher | **Не подключён к общему AVWK telemetry path**. Требуется typed topic→point binding, source timestamp/quality, QoS/dedup/session semantics, TLS/SecretStore и bounded offline behavior с Rust ingress. Broker PUBACK не равен durable Station Runtime receipt. |
| BACnet MS/TP | `bacnet-mstp-c-worker/src/main.c` явно возвращает not-operational и перечисляет отсутствующие FSM license, RS-485 HAL, Rust serial lease, Supervisor lifecycle и Data Plane admission | Не объявлять operational. После закрытия license/HAL/lease/lifecycle подключить тот же Rust Data Plane и проверить token/frame timing, master/slave state, retry, duplicate/stale frame behavior и device discovery. |
| Worker lifecycle / Host control | Отдельные Rust control/session/stop modules и C workers | Не смешивать process lifecycle heartbeat/STOP с telemetry data plane. Сохранять STOP v1, process identity, epoch fencing и quarantine semantics. |

Эта таблица фиксирует состояние исходников на HEAD `f318dbdcfac0a744b94abe4c7baf3eb92f6f2b7b`; она не объявляет драйверы полностью Niagara-compatible или production-ready.

## 5. Niagara archive coverage

В reference archive доступны как минимум следующие семейства модулей для независимого поведенческого анализа:

- BACnet: `bacnet-rt.jar`, `bacnet-ux.jar`, `bacnet-wb.jar`, `bacnetAws-*`, `bacnetOws-*`, `bacnetUtil-rt.jar`.
- Modbus: `modbusCore-*`, `modbusAsync-*`, `modbusTcp-*`, `modbusSlave-*`, `modbusTcpSlave-*`.
- SNMP: `snmp-rt.jar`, `snmp-wb.jar`, `nSnmp-rt.jar`, `nSnmp-wb.jar`, `docSnmp-doc.jar`, `docNsnmp-doc.jar`.
- Общая драйверная модель и менеджеры: `driver-rt.jar`, `driver-wb.jar`, `basicDriver-rt.jar`, `devIpDriver-*`, `devSerialDriver-rt.jar`, `niagaraDriver-*`.

Названия модулей — индекс источников, а не доказательство уже выполненного анализа всех классов. Для каждого перенесённого поведения evidence должен указывать конкретный XML/class/member и соответствующий AVIC source/test.

## 6. Release gate на каждый Rust ↔ C boundary

- [ ] Niagara type/property/manager behavior source identified.
- [ ] Rust typed contract and ownership documented.
- [ ] C codec/transport behavior matches the contract.
- [ ] Shared Rust/C golden vectors and rejection-precedence tests pass.
- [ ] Identity, generation, epoch, sequence and correlation are fenced.
- [ ] Quality, timestamps, status flags and diagnostics survive end-to-end.
- [ ] Discovery/import and tree projection use canonical Rust objects.
- [ ] Physical writes remain disabled unless Command Engine authorization, audit, interlocks and readback are all present.
- [ ] Linux and Windows CI pass; simulator E2E and negative tests pass.
- [ ] No Python/Java runtime, fallback, test harness or release dependency introduced.

Readiness percentages may be reported only from verified implementation and tests. A checked source file or passing codec test alone is not end-to-end evidence.
