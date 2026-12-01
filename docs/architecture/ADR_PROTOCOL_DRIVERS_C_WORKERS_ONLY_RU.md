# ADR — Единая архитектура протокольных драйверов AVIC (C Workers only)

**Статус:** принято; обязательное архитектурное решение  
**Дата:** 2026-12-01  
**Область:** все протокольные драйверы AVIC, Rust Supervisor, Rust Station Runtime, Python Engineering/Core  
**Приоритет:** это решение заменяет прежние исключения и варианты реализации драйверов.

## 1. Решение

1. Все протокольные драйверы AVIC реализуются как отдельные C Worker-процессы.
2. Единственное исключение KNX также отменено: KNX реализуется как C Worker и поддерживает только KNXnet/IP.
3. Python-драйверы, Python Adapter Host, Python subprocess launcher и Python-владение жизненным циклом драйверов не являются целевой архитектурой.
4. Rust Supervisor — единственный владелец запуска, остановки, watchdog, timeout, restart, process identity, fencing и recovery каждого Worker.
5. Rust Station Runtime — владелец Point/Signal Runtime, телеметрии, FBD, Command Engine и локального состояния команд.
6. Python Core/Engineering отвечает за конфигурацию, проект, компиляцию, каталог и deployment orchestration. Он не исполняет протокольный ввод/вывод и не владеет процессами драйверов.

Это решение не означает, что все драйверы уже переписаны на C или прошли acceptance. Реализация и миграция выполняются поэтапно.

## 2. Область KNX — только KNXnet/IP

В целевой scope KNX входят:
- KNXnet/IP Tunneling;
- KNXnet/IP Routing / Multicast;
- cEMI frame handling;
- Group Address read/write и обработка ответов;
- основные типы данных DPT с явной таблицей поддерживаемых типов;
- управление соединениями/туннелями, heartbeat, timeout, reconnect и bounded queues;
- корректная обработка sequence, duplicate, out-of-order, quality и timestamps;
- диагностические счётчики, ошибки и причины потери связи.

Не входят в scope AVIC KNX Worker:
- USB, UART, serial;
- TPUART и прямой доступ к последовательным KNX-интерфейсам;
- KNX TP через локальный последовательный адаптер;
- knxd как обязательная или опциональная runtime-зависимость AVIC;
- любые Python KNX adapters.

KNX IP Secure и KNX Data Secure не заявляются поддерживаемыми в первой реализации. Они могут быть добавлены только отдельным ADR/расширением scope, реализацией key management и security tests.

## 3. SNMP — отдельный C Worker

SNMP входит в обязательный набор C Workers и не реализуется как Python-плагин или Python Adapter Host.

## 4. MQTT — отдельный C Worker для Edge-to-Cloud

MQTT является обязательным C Worker, а не Python-клиентом. Его основная роль — исходящее соединение Station/AVIC Controller к брокеру через NAT/firewall/mobile uplink, подписка на внешнюю телеметрию и публикация разрешённых Station Runtime событий после отдельного Command/Data policy. Брокер не заменяет Station Runtime, Point Runtime или локальный WAL.

Целевой MQTT Worker:
- Eclipse Paho MQTT C `MQTTAsync` — выбранная базовая библиотека; конкретная версия, лицензии EPL-2.0/EDL-1.0, NOTICE/SBOM и собранные компоненты фиксируются в dependency inventory.
- MQTT 3.1.1 и MQTT 5.0; MQTT 5 properties/session expiry/reason codes проходят отдельные compatibility tests.
- TLS 1.2+ минимум, hostname verification и доверенная CA chain обязательны для production; mTLS поддерживается как целевой вариант для AVIC Controller ↔ broker. Plain TCP допускается только в локальном тестовом профиле и никогда не маркируется production-secure.
- Username/password, client certificate/private key и другие секреты передаются только через SecretStore-backed secure handoff; запрещены raw secrets в JSON IPC, argv, environment, логах и project exports. Поддержать ротацию credentials/certificates без утечки и с контролируемым reconnect.
- QoS 0/1/2 поддерживаются с точной семантикой. QoS 1 допускает дубликаты; QoS 2 не является end-to-end exactly-once для Point Runtime/WAL. Обработка должна иметь message identity/deduplication и явную application idempotency policy.
- Persistent sessions, stable client identity, session expiry, subscription restoration, retained messages и Last Will / Testament должны иметь явно заданную конфигурацию и тесты. LWT/Death не заменяет Worker fencing, а Birth/online не означает, что точки уже GOOD.
- Paho callbacks не блокируют IPC/Station Runtime. Callback копирует bounded payload/topic/properties в ограниченный ring buffer, освобождает Paho-owned memory и возвращается. Отдельный writer/IPC thread выполняет доставку с backpressure.
- Все in-flight/offline buffers имеют count+byte limits, TTL/expiry, overflow policy, diagnostics и resource ceiling. Неограниченная очередь запрещена; при overflow критические данные не теряются молча.
- Store-and-Forward для истории принадлежит Station Runtime WAL/локальному durable spool, а не volatile MQTT client memory. Worker queue и broker QoS ACK не равны durable history ACK. Для входящих QoS 1/2 нельзя заявлять durable acceptance, пока не реализована и не проверена схема ручного ACK после WAL receipt или эквивалентный replay/dedup protocol. QoS 0 не даёт брокерной гарантии доставки.
- Report-by-exception/deadband — политика источника/публикации, не гарантия MQTT. AVIC сохраняет source timestamp, receive timestamp, typed value, quality, source identity, generation/sequence и stale semantics; heartbeat/keepalive не подменяет point freshness.
- Sparkplug B (Eclipse Tahu / protobuf profile) — отдельный целевой interoperability слой поверх MQTT: NBIRTH/NDEATH, DBIRTH/DDEATH, metric aliases/types/timestamps, payload schema и state transitions. Нельзя объявлять Sparkplug B support до protobuf/Tahu implementation, conformance vectors и broker/edge acceptance. Birth/Death не являются сертификатами; это protocol lifecycle messages.
- MQTT publish/control не обходит Rust Station Runtime Command Engine. Publish в поле остаётся выключенным, пока не пройдены LEASE → ARB → VALID, fencing, idempotency, ACK/readback и authorization gates.

DEV267 был ранним read-only subscribe prototype. По состоянию DEV353 C Worker использует MQTT 3.1.1 over TLS 1.2 с обязательной CA-chain и hostname verification; plain TCP отклоняется. Это не означает production readiness: mTLS/SecretStore credential handoff, MQTT 5/Sparkplug B, durable Outbox/ACK, lifecycle под Rust Supervisor и прямой authenticated Data Plane в Station Runtime остаются незакрыты. Текущий Python adapter/launcher — только `PROTOTYPE / LEGACY INTEGRATION PATH`; он не является целевым production runtime.

### MQTT-specific Architecture Gates

1. TLS certificate chain + hostname verification, mTLS/credential delivery, secret rotation and negative certificate tests.
2. QoS 0/1/2 duplicate/reconnect/session-expiry tests; explicit message identity and idempotency.
3. Paho callback thread isolation, bounded ring by count+bytes, queue saturation/flood tests and bounded shutdown.
4. Offline spool/WAL crash recovery, disk-full/power-loss, replay ordering, duplicate suppression and durable receipt semantics. `VOLATILE_ACCEPTED` is not durable.
5. Supervisor owns process identity/lifecycle; Worker→Station Runtime direct Data Plane path, no Python launcher/adapter hot path.
6. MQTT 3.1.1/5.0 broker matrix, Windows/Linux CI, sanitizer/soak and reconnect tests.
7. Sparkplug B only after Tahu/protobuf conformance and NBIRTH/NDEATH/DBIRTH/DDEATH lifecycle tests.
8. MQTT publish remains disabled until Command Engine acceptance; protocol PUBACK/PUBCOMP is not physical readback.

### 4.1 Обязательный MQTT Uplink Outbox contract

MQTT uplink обязан реализовывать правила Transactional Outbox из нормативного Runtime ADR:
- локальный Station Runtime WAL — единственный источник истины и долговременное хранилище неподтверждённого uplink;
- раздельные `Uplink Cursor` и `Durable Ack Cursor`; после crash/reconnect replay начинается с первого sequence после `Durable Ack Cursor` (или первого неподтверждённого из восстановленного durable in-flight ledger), а не с последнего cursor выдачи;
- bounded batches (начальный ориентир 50–100 записей с item/byte limits) и минимальный ограниченный RAM buffer в C Worker;
- MQTT `PUBACK` = только `TRANSPORT_ACCEPTED`, освобождает transport buffer, но не разрешает WAL deletion/compaction;
- только аутентифицированный прикладной `STORAGE_DURABLE_ACK` / `REMOTE_DURABLE_ACK` после durable commit на центральном Station Runtime может продвинуть непрерывный `Durable Ack Cursor`;
- центральная дедупликация атомарна по `(Station ID, Generation, Source Identity, Sequence)`; повторная доставка не создаёт повторных записей и side effects;
- потеря ACK, reconnect и crash приводят к безопасной повторной отправке; end-to-end exactly-once не заявляется;
- WAL compaction разрешена только для последовательностей, подтверждённых всеми обязательными destinations/replicas; PUBACK/QoS/broker persistence недостаточны;
- обязательны fault tests для crash до/после PUBACK и remote durable commit, duplicate/gap/out-of-order, forged/replayed ACK, broker outage, WAL full и restart/replay.

MQTT inbound и полевой ingress не наследуют эту семантику: `VOLATILE_ACCEPTED` остаётся отдельным локальным Worker Data Plane ACK. `TRANSPORT_ACCEPTED` и `STORAGE_DURABLE_ACK` относятся к uplink/federation и не должны смешиваться с ACK команд или физическим readback.

## 5.1 Единая классификация потоков и буферизации

| Класс потока | Примеры протоколов | Буфер внутри C Worker | ACK | Поведение при обрыве |
|---|---|---|---|---|
| **Циклический опрос (Polling)** | Modbus, BACnet polling, SNMP GET/GETNEXT/GETBULK | Минимальный bounded буфер: один кадр/ответ или ограниченный snapshot; без долговременной очереди | `VOLATILE_ACCEPTED` после приёма Runtime; не означает durable WAL commit | Runtime выставляет Communication Failure / Stale по timeout и freshness policy. После восстановления Worker выполняет полный или policy-defined re-poll; пропущенные samples не выдумываются. |
| **Событийный (Event / CoV)** | KNX group telegrams, BACnet CoV, SNMP TRAP/INFORM, будущие IEC-104 | Ограниченный кольцевой RAM buffer с жёсткими item/byte limits, счётчиками и backpressure где протокол допускает | `VOLATILE_ACCEPTED` после приёма Runtime; не является durable receipt | При overflow Worker выставляет Buffer Overflow / Uncertain / gap diagnostic и счётчики потерь. Replay возможен только при поддержке источника; гарантия без потерь не заявляется без source replay/durable receipt. |
| **Uplink / Репликация** | MQTT (Sparkplug B), Station Sync / Federation | Минимальный bounded network/in-flight buffer; не offline spool | `TRANSPORT_ACCEPTED` (например MQTT PUBACK) плюс `STORAGE_DURABLE_ACK` от центрального Runtime | Повторная доставка из локального Station Runtime WAL/Outbox по `Durable Ack Cursor`; идемпотентность и durable ACK на приёмнике. C Worker не хранит долговременную очередь. |

**Нормативное правило владения диском:** ни один AVIC C Worker и ни Rust Supervisor не создаёт собственный protocol spool, WAL, historian, alarm journal или долговременный retry-файл. Дисковый WAL, журналы, retention, compaction, storage quota и flash-wear policy принадлежат исключительно Rust Station Runtime. C Workers остаются bounded stateless/in-memory процессами; Supervisor управляет lifecycle/control plane и не становится хранилищем данных.

Временные credential/certificate/config files, необходимые протокольному стеку и управляемые SecretStore/Deployment policy, не являются data spool и не могут содержать telemetry/event backlog.

**Нормативные границы:**
- `VOLATILE_ACCEPTED` применяется к входящему полевому Worker → локальный Runtime ingress; не гарантирует durable storage.
- Event RAM ring buffer — только краткосрочная защита от микрозадержек. При заполнении обязательны overflow/quality/gap signals; скрытая потеря запрещена.
- MQTT/uplink ACK определяется разделом 4.4 Runtime ADR: PUBACK — транспортный уровень, `STORAGE_DURABLE_ACK` — durable commit приёмником.
- Polling timeout меняет point communication quality/freshness; восстановление GOOD требует нового успешного опроса.
- Буферные лимиты задаются одновременно в items и bytes, входят в ресурсные ограничения Worker и проверяются fault-injection тестами.

### 5.2 Stateless Storage Rule — обязательный постулат

**Ни один C Worker не владеет дисковым WAL, историей, политиками retention или compaction.** Все долговременное хранение, журналирование, storage quota и flash-wear policy сосредоточены исключительно в Rust Station Runtime.

Зона ответственности C Worker ограничена:
1. Протокольным обменом с внешним оборудованием или транспортом.
2. Ограниченной in-memory буферизацией с жёсткими item/byte/resource limits.
3. Передачей данных и приёмом команд через согласованный Authenticated Binary IPC.

C Worker не создаёт собственные protocol spool, telemetry/event WAL, historian, alarm journal или долговременные retry-файлы. Исключение — временные credential/certificate/config materials, управляемые SecretStore/Deployment policy; они не могут содержать телеметрию, события или очереди повторной отправки. Rust Supervisor также не является владельцем data persistence.

#### Enforcement in repository

- Architecture Gate требует пять production C Worker roots: Modbus (`native-workers/c-worker`), BACnet (`bacnet-c-worker`), KNX (`knx-c-worker`), SNMP (`snmp-c-worker`) и MQTT (`mqtt-c-worker`).
- Gate выполняет heuristic source scan по C/C++ исходникам и заголовкам всех пяти roots; блокируются SQLite open, `fopen/open/freopen`, `wal_path/spool_path`, `telemetry.wal/event.wal`. Отсутствующий Worker root также блокирует gate.
- Для MQTT Paho задан `MQTTCLIENT_PERSISTENCE_NONE`; durable history/outbox не хранится в MQTT Worker.
- Это source-level guard, а не доказательство отсутствия любого возможного filesystem API: обязательны review, platform CI, overflow/fault injection и runtime acceptance.


### 5.3 Гарантии доставки и поведение при сбоях

- **Polling:** Worker держит Last Value Cache и ограниченный буфер одного кадра/IPC snapshot. Потеря связи переводит точки в Communication Failure/Stale по timeout и freshness policy. После восстановления GOOD разрешён только после нового успешного опроса; пропущенные samples не синтезируются. После рестарта Runtime выполняет полный или policy-defined re-poll.
- **Event / CoV:** Worker держит ограниченный RAM ring buffer. Слот освобождается после получения `VOLATILE_ACCEPTED` от Station Runtime. При заполнении Worker выставляет Buffer Overflow/Uncertain и gap/loss diagnostics/counters; скрытая потеря запрещена. Replay гарантируется только если его поддерживает источник или протокол; `VOLATILE_ACCEPTED` не является durable receipt.
- **Uplink / Federation:** Worker держит только минимальный bounded network/in-flight buffer. `TRANSPORT_ACCEPTED` (MQTT PUBACK) освобождает transport buffer, но не WAL. Только `STORAGE_DURABLE_ACK` после durable commit на центральном приёмнике продвигает `Durable Ack Cursor` и может разрешить compaction по правилам Runtime ADR §4.4.
- Все буферы ограничиваются одновременно количеством элементов и байтами; overflow, backpressure и drop counters наблюдаемы. Worker не блокирует локальный FBD, Command Engine или safety path из-за uplink/telemetry congestion.

### 5.4 Разделение ACK для Uplink / MQTT

- `TRANSPORT_ACCEPTED` / MQTT `PUBACK` подтверждает приём публикации брокером и позволяет освободить соответствующий оперативный сетевой буфер C Worker. Он **не** подтверждает durable запись на центральной станции и **не** разрешает удалять записи из локального WAL.
- `STORAGE_DURABLE_ACK` — аутентифицированное прикладное подтверждение центрального приёмника после durable commit диапазона, идентифицированного `(Station ID, Generation, Source Identity, Sequence)`. Только оно продвигает `Durable Ack Cursor`; применяются непрерывность диапазона, проверка адресата/Generation/Source, replay protection и идемпотентная дедупликация.
- При потере ACK после PUBACK возможна повторная доставка. Контракт — at-least-once с дедупликацией, не end-to-end exactly-once. WAL compaction остаётся исключительно решением Station Runtime и учитывает все обязательные destinations.

### 5.5 Исполнение команд и fencing

- Все команды к физическому оборудованию формирует и авторизует только Rust Station Runtime Command Engine. C Worker получает команду по тому же Authenticated Binary IPC, с уникальными `Command ID`, `Generation`, `Epoch`, `Session ID`, sequence и deadline.
- Перед записью в физическую шину Worker проверяет активную binding/session identity и точное совпадение Generation/Epoch; stale generation, revoked session, истёкший deadline, повтор/конфликт Command ID и неверный sequence отклоняются до bus side effect.
- Worker не реализует собственные RBAC, priority arbitration или обход Command Engine. Проверка Worker — дополнительный fencing/validity barrier, а не замена LEASE → ARB → VALID в Runtime.
- Worker возвращает раздельные transport/protocol outcomes и, где доступно, физический readback. Нормализованные результаты включают `EXECUTED`, `TIMEOUT`, `BUS_ERROR`, `REJECTED_FENCING`; `EXECUTED` означает подтверждённое выполнение по определённой семантике протокола и не должен автоматически трактоваться как физический readback.
- Отсутствие результата до deadline, crash в неопределённой точке передачи или потеря ACK переводятся Command Engine в `OUTCOME_UNKNOWN` / Uncertain. Автоматический retry разрешён только при явной idempotency policy и безопасной стратегии readback/reconciliation; повтор SET/write по умолчанию запрещён.
- Командные тесты обязательны: stale Generation/Epoch, revoked/reused Session, expired deadline, duplicate Command ID, crash before/after bus write, потеря protocol ACK, timeout и mismatch между ACK и physical readback.

## 5. Единый контракт каждого C Worker

Целевой профиль SNMP Worker:
- manager/poller: SNMP GET, GETNEXT и GETBULK для чтения OID;
- приём SNMP TRAP и INFORM на выделенном UDP endpoint с ограниченной очередью и защитой от flood;
- SNMPv3 authPriv (аутентификация и шифрование) — обязательный целевой защищённый профиль для production;
- SNMPv1/v2c допускаются только как явно включаемый legacy/interoperability режим, преимущественно read-only, с community из SecretStore; community не попадает в логи, конфигурационные экспорты и диагностические сообщения;
- SNMP SET выключен по умолчанию и может быть реализован только через Station Runtime Command Engine, с OWN/lease, fencing, deadline, idempotency policy и отдельным readback;
- UDP timeout/retry ограничены; повтор GET допустим по read policy, повтор SET после неопределённого исхода запрещён без явной idempotency/readback стратегии;
- OID bindings типизированы, ограничены по количеству/размеру и имеют явную конвертацию SNMP ASN.1 types → AVIC value/quality.

Первый C slice включает отдельный Worker process, общий IPC identity/fencing scope и ограниченный BER/SNMPv2c GET/Response codec с malformed-packet tests. Наличие codec не означает готовность сетевого polling, SNMPv3 security, traps/informs, SecretStore delivery или команд. Эти части остаются отдельными acceptance gates и не должны обозначаться как поддерживаемые до реализации и CI.

## 5. Единый контракт каждого C Worker

Каждый Worker обязан:
- запускаться и завершаться только через Rust Supervisor;
- иметь уникальные Worker ID, Driver Instance ID, Session ID, Artifact ID, Generation и Epoch;
- подтверждать READY только после проверки конфигурации и готовности протокольного стека;
- использовать аутентифицированный Worker Data/Control IPC с Station Runtime;
- публиковать телеметрию напрямую в Station Runtime; Supervisor не является hot data proxy;
- принимать физические команды только от Station Runtime Command Engine по обратному каналу;
- проверять generation/fencing, sequence, command_id, deadline и idempotency policy;
- разделять transport ACK, protocol ACK и физический readback;
- иметь bounded queues, rate limits, backpressure, storm isolation и resource limits;
- корректно обрабатывать timeout, disconnect, reconnect, restart, stale session и duplicate frames;
- публиковать канонические value/quality/timestamps/source_id/generation/sequence/status_flags/schema_version;
- не создавать параллельный Python путь к тому же физическому устройству.

## 6. Владение и потоки

**Control Plane:** Python Engineering → Rust Supervisor → lifecycle C Worker.  
**Telemetry Data Plane:** C Worker → Rust Station Runtime → Point/Signal Runtime → FBD / consumers.  
**Command Data Plane:** UI/API/FBD/Safety/Remote → Rust Command Gateway/OWN → bounded command IPC → C Worker → protocol result; физический readback возвращается отдельным telemetry feedback через Point/Signal Runtime.

Supervisor не маршрутизирует высокочастотные значения и команды. Python не запускает, не перезапускает и не завершает Workers.

## 7. Legacy и миграция

Любая существующая Python-реализация драйвера, Python Adapter Host или прежний launcher:
- помечается `LEGACY / NON-EXECUTING` в целевой конфигурации и документации;
- не может одновременно владеть тем же Driver Instance/физическим интерфейсом с C Worker;
- сохраняется только как миграционный материал до подтверждённой замены;
- удаляется отдельным изменением после проверки отсутствия production references, миграционных тестов и обновления документации.

Запрещено считать старый Python код частью целевой runtime-архитектуры или добавлять новые функции в него.

## 8. Architecture Gates — обязательные проверки для каждого драйвера

PR/изменение драйвера блокируется, если:
1. Worker не является C-процессом (KNX также);
2. lifecycle или recovery принадлежат Python либо другому компоненту вместо Rust Supervisor;
3. телеметрия/команды проксируются через Supervisor в hot path;
4. существует обход Command Engine или второй владелец физических команд;
5. ACK ошибочно трактуется как подтверждение физического состояния;
6. отсутствует generation/session/epoch fencing или проверка process identity;
7. нет bounded queues, backpressure, fairness и защиты от storm;
8. не определено поведение при рестарте, потере IPC, stale frame, duplicate command и неопределённом исходе записи;
9. нет contract, integration и fault-injection тестов для применимого поведения;
10. заявлена поддержка платформы/функции без фактического CI/acceptance.

Обязательная матрица тестирования каждого Worker:
- протокольные encode/decode и malformed frames;
- connect/disconnect/reconnect и сетевые таймауты;
- sequence/duplicate/out-of-order и stale generation;
- телеметрические storm/fairness/backpressure;
- команда, transport/protocol ACK, timeout и readback;
- аварийное завершение Worker во время чтения и во время записи;
- restart/recovery и fencing старой сессии;
- Windows и Linux, если обе платформы заявлены;
- ресурсные пределы и длительный soak test.

## 9. Порядок реализации

1. Закрыть Rust Supervisor и реальный Supervisor ↔ Station Runtime control/admission transport.
2. Завершить C Worker contract и общий harness/conformance suite.
3. Привести существующие Modbus C и BACnet C Workers к единому контракту.
4. Реализовать KNX только как C Worker для KNXnet/IP (Tunneling + Routing); USB/UART/TPUART/serial не входят в первую реализацию.
5. Реализовать SNMP только как C Worker: read-only SNMPv1/v2c foundation, затем SNMPv3 USM authPriv, GETNEXT/GETBULK и Trap/Inform по отдельным acceptance gates.
6. Перевести MQTT C Worker с DEV267 prototype на Rust Supervisor lifecycle + direct Station Runtime Data Plane; закрыть TLS/SecretStore, QoS/durability, offline WAL and MQTT 5/Sparkplug gates.
7. Перевести DriverManager на единый IPC contract; удалить старый Python process launcher после миграции и тестов.
8. Удалить/архивировать Python adapters как неисполняемый legacy после подтверждённой замены.

Порядок не разрешает начинать KNX или любой другой драйвер в обход незакрытых архитектурных gates.

## 10. Критерии завершения

Решение считается внедрённым только после:
- фактического C Worker для каждого заявленного протокола;
- Rust Supervisor lifecycle ownership и подтверждённого fencing/recovery;
- реального двунаправленного IPC с Station Runtime;
- прохождения contract/integration/fault-injection тестов;
- CI на каждой заявленной платформе;
- русскоязычной документации с точным перечнем реализованного и ограничений.

Архитектурное решение принято сейчас; промышленная готовность отдельных Workers должна подтверждаться отдельно по результатам кода и испытаний.


## 11. Уточнение по KNX и SNMP (2026-12-01)

- KNX: единственный scope первой реализации — KNXnet/IP over Ethernet, Tunneling + Routing. Python/xknx — LEGACY / NON-EXECUTING, не fallback. USB/UART/TPUART/serial и knxd не входят в первую реализацию. Secure profiles — отдельные будущие этапы после security acceptance.
- SNMP: обязательный отдельный C Worker. Python SNMP adapters не являются целевой архитектурой. Первая функциональная ступень — read-only SNMPv1/v2c; SNMPv3 USM authPriv, GETNEXT/GETBULK, Trap/Inform и SET имеют отдельные gates. SET остаётся запрещённым до Command Engine integration.
- На текущем этапе SNMP C BER/v2c codec и development IPC control harness являются фундаментом, но не production-ready протокольным Worker: UDP polling, Supervisor lifecycle registration, secure credential delivery, Station Runtime Data Plane и hardware/agent acceptance ещё не завершены.
