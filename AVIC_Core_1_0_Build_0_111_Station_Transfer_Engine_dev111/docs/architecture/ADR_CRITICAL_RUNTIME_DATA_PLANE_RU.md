# AVIC Core — нормативная архитектура критического Runtime и Data Plane

Дата утверждения: 30.11.2026  
Статус: **обязательное архитектурное решение (ADR, normative)**  
Область: AVIC Core 1.0, Rust Supervisor, Rust Station Runtime, C Workers, Worker Data Plane, Command Engine, deployment и HA.

Этот документ фиксирует утверждённую 30 ноября архитектуру. Он имеет приоритет над более ранними DEV-описаниями, диаграммами и реализациями, если они противоречат ему. Старые документы сохраняются как исторические свидетельства, но противоречащие целевые решения считаются superseded/legacy и не могут использоваться как основание для нового production пути.

## Архитектурное уточнение DEV589 — Rust Engineering Core / FBD

Для устранения неоднозначности между первоначальной редакцией этого ADR и более поздним утверждённым Variant B действует следующее уточнение:

- Прежние формулировки разделов 2/2.1/3, назначавшие Python AVIC Core владельцем Engineering Plane или FBD compilation/artifact build, считаются **superseded** настоящей редакцией.
- Целевым владельцем канонической инженерной модели, FBD type system, validator, compiler/IR и artifact builder является **Rust Engineering Core**.
- Rust Station Runtime остаётся единственным владельцем FBD Scheduler и production execution.
- HTML5/JavaScript Workbench является редактором и клиентом versioned Rust Engineering APIs.
- Python может временно обслуживать migration/compatibility и существующие инженерные интерфейсы до переноса consumer paths, но не является целевым FBD compiler или executor. Python execution не допускается в production.
- Разделы этого ADR о владении Point/Signal Runtime, WAL, Data Plane, Command Engine, Worker lifecycle и C-only protocol Workers остаются нормативными и не меняются этим уточнением.

Нормативная детализация FBD находится в `ADR_RUST_FBD_ENGINE_RU.md`; целевая Variant B архитектура — в `ADR_RUST_ENGINEERING_CORE_AND_RUNTIME_RU.md`. При расхождении старых формулировок раздела 2.1 с этими решениями применяется настоящее уточнение.

## 1. Неподвижные принципы

1. **Единый владелец каждого ресурса и состояния.** Никакого второго process owner, Point/Signal owner, command owner или telemetry journal owner.
2. **Control Plane отдельно от Data Plane.** Supervisor управляет процессами и их жизненным циклом; он не становится транзитным узлом высокочастотной телеметрии.
3. **Fail-closed.** Неизвестная идентичность, версия, Generation, lease, authority, quality, состояние interlock или результат операции не трактуются как безопасные defaults.
4. **No silent fallback.** Ошибка C Worker, Rust Runtime, WAL или IPC не переключает production на старый Python driver, in-memory persistence или обходной канал.
5. **Одинаковая модель для Windows и Linux.** Windows — обязательная целевая платформа, Linux — обязательная платформа для будущих AVIC/JACE-подобных контроллеров. Успех одной ОС не доказывает готовность другой.
6. **Скорость не достигается обходом безопасности.** Все очереди, буферы, deadlines, retries, locks и состояния имеют явные пределы и наблюдаемость.

## 2. Целевая архитектура и владение

Целевой путь инженерии и исполнения:

`HTML5/JavaScript Workbench → Rust Engineering API / Rust Engineering Core → Project Store / Compiler / Artifact Builder → Rust Deployment Manager → Rust Supervisor + Rust Station Runtime`

Workbench — клиент versioned Rust APIs. Он отвечает за пользовательское представление, редактирование и взаимодействие, но не хранит вторую каноническую модель. Rust Engineering Core — единственный владелец инженерной конфигурации и сборки. Rust Supervisor и Rust Station Runtime остаются раздельными владельцами process lifecycle и station execution/data plane соответственно.

### 2.1 Rust Engineering Core — Engineering / Configuration Plane

Rust Engineering Core владеет:
- canonical Project / Application / Station / Network / Driver Instance / Device / Point model, stable IDs, typed relations, revisions и validation;
- Station configuration и engineering resources, включая FBD graph/pages, Graphics pages, bindings, schedules и инженерные сервисы;
- FBD type system, block/port contracts, graph validation, compiler/IR и immutable Station Artifact build;
- Engineering Tree API, typed read/query APIs, typed mutation commands, revision/CAS checks и canonical search/navigation;
- Driver catalog/manifests и configured Driver Instance model; обнаружение устройств/точек остаётся evidence-based inbox до явного принятия инженером;
- license enforcement, user identity integration, server-side RBAC/scopes, audit и security policy через отдельные Rust services;
- Rust Deployment Manager: compatibility validation, staging, activation request, Artifact ID/Generation coordination and deployment history.

HTML5/JavaScript Workbench:
- отображает дерево и views из Rust Engineering APIs;
- предоставляет редакторы FBD/Graphics и Inspector/Palette как клиентские представления canonical model;
- отправляет изменения только как versioned typed commands с object IDs, expected revisions и идемпотентным request identity;
- не считается границей безопасности: capabilities в UI — подсказки, а авторизация и аудит выполняются на стороне Rust;
- не создаёт synthetic Devices/Points и не хранит собственную authoritative copy инженерной модели.

Python не является целевым компонентом Engineering Plane, Runtime, API host или Workbench backend. Существующие Python services, FastAPI routes, editors, DriverManager и persistence consumers могут временно оставаться только как migration/compatibility paths до инвентаризации, переноса и проверки каждого consumer. Они должны быть явно помечены LEGACY / NON-EXECUTING там, где это применимо, не могут создавать второй source of truth или production fallback и удаляются после прохождения consumer audit, API parity, security и Windows/Linux regression gates.

### 2.2 Rust Supervisor — Process Control Plane

Rust Supervisor — единственный владелец OS lifecycle управляемых Worker и их process trees:
- запуск по доверенному и проверенному launch descriptor;
- process handles, containment, stdin/stdout/stderr и управляющие IPC sessions;
- startup/readiness handshake, lifecycle transitions, process watchdog, deadlines;
- graceful stop → bounded wait → kill → reap;
- restart/backoff, quarantine и process-generation fencing;
- проверка executable digest, worker identity и разрешённого профиля запуска;
- Host Control API, process health, lifecycle diagnostics и метрики.

Supervisor **не**:
- проксирует telemetry hot path и не принимает на себя роль общего telemetry broker;
- владеет canonical Point/Signal state, FBD Scheduler или WAL;
- выбирает telemetry commit index и не пишет Station ingress journal;
- исполняет полевые протоколы или HVAC/FBD control logic;
- обходит Command Engine, OWN, Lease, arbitration или safety interlocks.

Supervisor остаётся единственным владельцем lifecycle каждого Worker. Никакой Rust Engineering API service, HTML5 client, transitional Python service, adapter или watchdog не может параллельно запускать/останавливать тот же процесс.

### 2.3 Rust Station Runtime — Execution / Data Plane

Rust Station Runtime — авторитетный владелец исполнения станции:
- canonical Point/Signal Runtime: значения, quality, timestamps, source identity, sequence и Generation;
- admission и изолированные per-Worker telemetry lanes с общим Station ceiling и bounded fairness;
- FBD Scheduler и исполнение скомпилированных Station Artifacts;
- ingress WAL и восстановление telemetry state;
- Command Gateway / Command Engine, ownership/lease, arbitration, validation и command receipts;
- согласование Generation, Artifact ID, Worker session и Point Sequence;
- локальная автономность станции при недоступности Engineering/Core plane в пределах явно разрешённой политики.

Station Runtime не запускает и не завершает OS процессы Worker самостоятельно. Для этого он использует Rust Supervisor control plane. Он не должен передавать telemetry payload через Supervisor: C Worker Data Plane подключается непосредственно к Station Runtime по аутентифицированному локальному транспорту.

Station Runtime — единственный авторитетный владелец текущих значений точек и telemetry WAL. Транспортные очереди/кэши не являются вторым PointStore.

### 2.4 C protocol Workers

C Worker владеет только конкретным протокольным обменом, сетевыми/serial соединениями, преобразованием протокольных сообщений и ограниченными локальными буферами/диагностикой. Rust Supervisor единолично управляет OS lifecycle этих C Workers. C Worker не владеет Point Runtime, RBAC, лицензированием, командной арбитрацией, WAL или Station Artifact activation.

### 2.5 KNX — C Worker, только KNXnet/IP

KNX реализуется как отдельный C Worker под единым Native C Worker profile Rust Supervisor. Поддерживается только KNXnet/IP: Tunneling и Routing/Multicast. Python Adapter Host, xknx runtime, USB/UART/TPUART/serial и knxd исключены из целевой архитектуры. KNX IP Secure и Data Secure не входят в первую реализацию и не заявляются поддерживаемыми без отдельного ADR, key management и security acceptance.

## 3. Обязательная языковая политика драйверов — C Workers only

**Все протокольные драйверы AVIC реализуются как отдельные C Worker-процессы. Исключений по языку исполнения нет, включая KNX.** Rust Supervisor является единственным владельцем их OS lifecycle; Rust Station Runtime — владельцем Point/Signal, FBD и Command Engine. Rust Engineering Core владеет control/configuration/compilation/deployment plane и не исполняет протоколы.

- BACnet/IP и будущий BACnet MS/TP — C Worker.
- Modbus TCP и Modbus RTU — C Worker.
- MQTT — C Worker (Eclipse Paho C).
- SNMP — C Worker.
- OPC UA Client/Server — C Worker.
- Siemens S7 — C Worker.
- KNX — C Worker, только KNXnet/IP Tunneling и Routing/Multicast.
- Любой новый протокол — C Worker, если отдельное принятое ADR не изменит это решение.

Запрещено:
- Python protocol adapters, Python Adapter Host и Python subprocess runner в production;
- Rust как реализация полевого протокольного движка;
- загрузка native protocol libraries внутрь Python Core;
- Python fallback при отказе C Worker;
- одновременное владение одним Driver Instance со стороны legacy adapter и C Worker.

Старые Python adapters и прежние исключения KNX маркируются LEGACY / NON-EXECUTING. Они сохраняются только до завершения миграции и consumer audit; удаляются после подтверждения, что production paths используют C Workers, и после прохождения соответствующих тестов.

## 4. Worker IPC и Data Plane

### 4.1 Общие правила

- Один версионированный bidirectional IPC contract для управляющего взаимодействия Core / Supervisor / Worker там, где он определён соответствующим протоколом; несовместимые изменения требуют новой версии.
- Каждый Worker имеет уникальный trusted Registry binding, отдельную аутентифицированную OS session, worker identity, Station/Driver Instance scope и Generation.
- Один Worker не может публиковать данные от имени другого Worker.
- Каждая per-Worker lane имеет собственные item/byte/rate budgets, health, counters, sequence state и backpressure.
- Дополнительно действует общий Station resource ceiling.
- Fair scheduling обязателен: перегруженный/зависший Worker не блокирует соседние lanes.
- Process heartbeat/watchdog принадлежит Supervisor; point freshness/quality принадлежит Station Runtime. Эти сигналы не подменяют друг друга.

### 4.2 Прямой telemetry Data Plane

Целевой путь:

`C Worker ↔ authenticated local IPC ↔ Rust Station Runtime`

Rust Supervisor остаётся control plane. Он не принимает telemetry payload для последующей пересылки и не становится hot-path broker.

Worker Data Plane v1.0:
- ACK семантика остаётся **VOLATILE_ACCEPTED**: подтверждается admission полного кадра в bounded ingress lane/sequence acceptance, но не durable storage и не публикация Point Runtime;
- ACK не означает запись в Historian, выполнение команды или физический readback;
- ACK v1.0 нельзя переименовать в durable ACK без отдельной версии wire contract;
- Все C Workers, включая KNX, используют единый versioned Worker Data/Control IPC contract и общий conformance suite.

### 4.4 Uplink durability: WAL Outbox, MQTT transport ACK и remote durable ACK

Для восходящей передачи телеметрии/событий Station-to-Station, Edge-to-Cloud и MQTT применяется **Transactional Outbox Pattern**. Локальный Station Runtime WAL является источником истины; C Worker MQTT и брокер не являются хранилищем истории.

**Владение и курсоры**
- Station Runtime атомарно фиксирует исходящую запись в локальном WAL и делает её доступной в Outbox только после локального durable commit согласно выбранной WAL durability policy.
- Runtime ведёт отдельный монотонный `Uplink Cursor` (позиция чтения/выдачи) и отдельный `Durable Ack Cursor` (непрерывный диапазон, подтверждённый прикладным приёмником). Это разные состояния и они не могут подменять друг друга.
- Runtime выдаёт MQTT C Worker ограниченные batches; целевой начальный размер — 50–100 записей, конфигурируемый в пределах жёстких item/byte limits. Большие payload делятся или отклоняются по явной политике, без неограниченного RAM buffering.
- Worker хранит только небольшой bounded in-memory queue для сглаживания сетевых задержек. Долговременное накопление и replay принадлежат WAL/Outbox Station Runtime. Paho offline/in-flight buffering ограничивается и не считается durable spool.
- `Uplink Cursor` может продвигаться при успешной выдаче/постановке в ограниченную транспортную обработку по определённому протоколу, но это не разрешает удалять WAL сегменты. После рестарта незавершённые диапазоны восстанавливаются из WAL/Outbox и могут быть отправлены повторно.
- `Uplink Cursor` — cursor выдачи, а не checkpoint доставки: после crash/reconnect Runtime обязан восстановить replay с первого sequence после `Durable Ack Cursor` (либо с первого неподтверждённого sequence из восстановленного durable in-flight ledger). Нельзя возобновлять отправку только с последнего `Uplink Cursor`, иначе batch, переданный Worker до подтверждения, может быть потерян.

**Разделение подтверждений**
- `WAL_COMMITTED`: запись локально durable committed; только после этого она может быть доступна как гарантированная Outbox запись.
- `TRANSPORT_ACCEPTED` / MQTT `PUBACK`: брокер принял публикацию согласно MQTT QoS. Это разрешает освободить соответствующий оперативный буфер Worker, но НЕ подтверждает запись на центральной стороне и НЕ разрешает WAL compaction.
- `STORAGE_DURABLE_ACK` / `REMOTE_DURABLE_ACK`: аутентифицированный прикладной ACK от центрального Station Runtime после durable commit в его WAL. ACK содержит `Station ID`, `Generation`, `Source Identity` и подтверждённый непрерывный диапазон `Sequence ID` (или эквивалентный проверяемый набор диапазонов).
- `Durable Ack Cursor` продвигается только по непрерывно подтверждённому диапазону в правильном Station/Generation/Source scope. Пропуски, конфликтующие ACK, неизвестная Generation, неподтверждённая идентичность или ACK за пределами реально отправленного диапазона отклоняются и журналируются.
- Локальная WAL compaction/retention может удалить запись только если её sequence покрыта `Durable Ack Cursor` для всех обязательных uplink destinations/replicas, заданных политикой доставки. `PUBACK`, QoS 1/2, retained message, broker persistence или локальный transport queue сами по себе недостаточны.
- При потере связи между `PUBACK` и `STORAGE_DURABLE_ACK` отправка повторяется. Это ожидаемая at-least-once доставка; система не заявляет end-to-end exactly-once.

**Идемпотентность и защита от повторов**
- Центральный приёмник выполняет атомарную дедупликацию и durable commit по ключу `(Station ID, Generation, Source Identity, Sequence)` в той же транзакционной границе, что и запись данных/события и продвижение remote receive cursor.
- ACK отправляется только после durable commit и содержит идентичность потока и подтверждённый непрерывный sequence range. Повтор уже сохранённых записей возвращает согласованный ACK, но не создаёт повторных архивных записей, alarm/event transitions или side effects.
- `Generation` не позволяет смешивать последовательности разных Artifact generations; переход Generation требует явной reconciliation/finalization старого потока. Sequence gap, out-of-order и duplicate обрабатываются явно, без молчаливого пропуска.
- Прикладной ACK защищён аутентификацией канала/сообщения, проверкой Station authorization, Generation/Epoch и replay protection. MQTT topic ACL и broker PUBACK не заменяют проверку полномочий прикладного ACK.

**Надёжность и нагрузка**
- Backpressure от брокера/центрального Runtime распространяется на выдачу batches, но не блокирует локальный FBD, Command Engine и safety functions.
- WAL quota, свободное место, максимальный offline horizon, приоритеты alarm/event/telemetry, overflow policy и операторские предупреждения конфигурируются и наблюдаемы. Критические события нельзя молча удалять при заполнении.
- При заполнении локального WAL система применяет заранее определённую fail-safe retention/admission policy; она не переключается на RAM-only persistence и не объявляет данные доставленными.
- Тесты обязательны: crash до/после PUBACK; crash до/после remote durable commit; потеря remote ACK; duplicate/out-of-order/gap; неверный Station/Generation/Source; forged/replayed ACK; рестарт Worker/Runtime; broker outage и длительный offline; заполнение WAL; compaction при частичных/нескольких destination ACK; восстановление без потери и без повторных side effects.

**Граница ACK**
- Входящий полевой Worker → локальный Station Runtime по Worker Data Plane v1.0 по-прежнему использует `VOLATILE_ACCEPTED`; это не меняется данным разделом.
- Восходящий Uplink/Federation/MQTT использует отдельную семантику `TRANSPORT_ACCEPTED` и `STORAGE_DURABLE_ACK`. Нельзя переименовывать или переиспользовать `VOLATILE_ACCEPTED` как один из этих ACK.
- MQTT QoS 0/1/2 задаёт только транспортную семантику. Даже QoS 2 не обеспечивает end-to-end exactly-once для WAL, Point Runtime, Historian или alarm/event side effects.

### 4.3 Обязательная проверка каждого драйвера

Ни один C Worker не допускается в production только на основании общего теста библиотеки. Для каждого протокола и каждого профиля отдельно обязательны:
1. Registry binding, scope и source identity;
2. OS peer authentication / ACL / process identity;
3. bounded per-Worker queues и общий Station ceiling;
4. fairness при flood/slow reader/timeout;
5. fault isolation при crash, hang, malformed payload и reconnect;
6. monotonic sequence, duplicate/gap detection и stale Generation fencing;
7. protocol-to-PointQuality mapping без угадывания;
8. lifecycle через единственный Rust Supervisor;
9. observability по Worker: health, queue depth/bytes, latency, last-good, quality и fault reason;
10. Linux и Windows CI, negative tests, soak и hardware acceptance по применимости.

Отсутствующий тест означает NOT PASSED. Production admission gate остаётся закрытым, пока не доказана вся цепочка конкретного Worker.

## 5. Point / Signal ownership и FBD execution

- Station Runtime — единственный владелец текущих Point/Signal values, quality, timestamps, Generation и sequence.
- FBD хранится как часть Station Project в инженерной модели Core, компилируется в versioned Station Artifact и исполняется Station Runtime.
- Один и тот же скомпилированный FBD model должен иметь целевой runtime path как для PC SCADA, так и для будущих Linux/JACE-подобных контроллеров.
- Rust Engineering Core владеет authoring, validation и compilation FBD; HTML5/JavaScript Workbench является его клиентом. Production execution deployed controller logic принадлежит только Rust Station Runtime.
- FBD Scheduler находится только в Rust Station Runtime; ни Python, ни Rust Supervisor не запускают независимый конкурирующий scheduler.
- Каждый FBD block имеет stable Block ID, block type и versioned state schema; Station Artifact фиксирует используемые block versions и dependencies. Добавление/удаление/обновление блока не должно молча ломать существующий проект или менять состояние блоков без явной migration policy.
- При activate Runtime проверяет совместимость block/state schemas и выполняет только объявленную детерминированную migration; если обязательная migration невозможна, activate отклоняется и активная Generation остаётся неизменной. Таймеры, интеграторы, PID, latch и edge-trigger state нельзя молча сбрасывать.
- HMI/mimic и API читают авторитетный Point Runtime snapshot; любые команды из UI/FBD/API проходят через Command Engine.

## 6. Command Gateway / Engine — обязательный путь команд

Ни один источник не обращается напрямую к протокольному Worker для физической записи. Источники (Web/HMI, API, FBD, Scheduler, Safety, Remote и internal services) проходят единый логический путь:

`Source → Command Gateway → Command Engine → OWN / Authority / Lease → Arbitration / Fencing → Validation / Interlocks → Worker transport`

Обязательные проверки:
- **LEASE:** действующая authority/ownership lease для объекта и активного owner;
- **ARB:** priority arbitration, конфликт команд, fencing token / epoch и детерминированный выбор победителя;
- **VALID:** RBAC/capability, Generation, quality, диапазоны, interlocks, device state, command expiry/deadline и safety policy.

Правила:
- OWN/Authority/Lease и arbitration не обходятся никаким источником, включая FBD и внутренние сервисы.
- ACK/NACK транспортного уровня, ACK протокола и физический readback — разные события.
- SENT/ACK не доказывает физическое исполнение. Подтверждение физического состояния приходит из независимого readback/feedback по политике устройства.
- Если устройство не поддерживает remote fencing, уже отправленный пакет физической команды нельзя отозвать. При разрыве связи/неопределённом исходе команда получает состояние OUTCOME_UNKNOWN; требуется независимый physical readback и reconciliation.
- Toggle/reset/start/stop и другие неидемпотентные команды нельзя безусловно replay после неопределённого исхода.
- Telemetry WAL не является command journal; восстановление telemetry не повторяет физические команды.
- Для Command Engine HA не допускаются два активных владельца одного объекта; lease/epoch fencing и ownership переход должны исключать split-brain.

## 7. Deployment, Artifact ID и Generation

Цепочка deployment:

1. Core Project Store / Compiler создаёт неизменяемый Station Artifact.
2. Artifact получает стабильный Artifact ID, content digest, compatibility manifest и целевой Station identity.
3. Deployment Manager передаёт Artifact в Station Runtime через Supervisor-controlled management path.
4. Runtime выполняет **stage**: проверяет digest, schema/runtime compatibility, worker compatibility, dependencies и ресурсы; активный Artifact не меняется.
5. Отдельная явная **activate** операция фиксирует новый Generation и переключает активный Artifact атомарно на согласованной commit boundary.
6. Workers и Station Runtime принимают только разрешённые Artifact ID / Generation; старые процессы и сообщения fenced.
7. Ошибка stage не влияет на активную Generation. Ошибка activate должна приводить к однозначному состоянию и безопасному rollback/hold, не к смешению двух поколений.

Никакого частичного deploy, silent overwrite или worker/runtime tag mismatch. ACK о stage не означает activate; deployment state и runtime state наблюдаемы раздельно.

## 8. Durable telemetry ingress и WAL

- Ingress WAL принадлежит только Rust Station Runtime.
- Rust Supervisor не открывает, не блокирует, не читает и не пишет telemetry WAL.
- C Workers не имеют filesystem доступа к WAL и не назначают commit index.
- Rust Engineering Core и его Durable Project Store являются единственным engineering configuration persistence owner; они не являются telemetry WAL и не служат fallback для Station Runtime.
- WAL содержит проверенные telemetry batches и доверенные Station/Artifact/Worker/Generation metadata; command journal физического управления отделён.
- Восстановление принимает только непрерывный verified prefix; incomplete final tail может быть обрезан по строгим правилам; complete corruption приводит к fail-closed и сохранению исходного файла.
- Один batch — атомарная транзакция всех Point samples и соответствующего Point Sequence cursor.
- Durable ordering: validate → append WAL → OS durable flush → atomic publish Point/Sequence state → durable receipt.
- При неизвестном результате flush Runtime не выдаёт durable receipt и не принимает молча volatile fallback.
- Worker Data Plane v1.0 ACK остаётся VOLATILE_ACCEPTED. Durable ACK требует отдельной версии transport receipt, idempotency key, exact retry semantics, atomic Point/Sequence publish и acceptance на Windows/Linux.
- Checkpoint/compaction/retention и disk-full policy обязаны сохранять uncheckpointed data; удаление неподтверждённых записей запрещено.

## 9. Отказоустойчивость и HA

### 9.1 Worker / Station local recovery

- Power loss, process crash, IPC loss, device disconnect и host restart обрабатываются явными lifecycle/recovery state machines.
- После рестарта Worker получает новое Generation; сообщения старого поколения fenced.
- Fencing проверяет process identity вместе с Worker ID, Station/Driver scope, Artifact ID, Generation и активным epoch/session/sequence; PID сам по себе не доказывает идентичность процесса или право публикации.
- Station Runtime отвергает stale Generation/epoch/session и sequence regression; Supervisor подтверждает остановку старого process tree до разрешения новой C Worker generation.
- Serial resource ownership не освобождается, пока завершение старого process tree не подтверждено.
- Protocol reconnect и process restart — разные состояния; сетевой disconnect сам по себе не всегда требует перезапуска процесса.
- Quarantine для security/protocol violation не снимается watchdog автоматически без явного recovery decision.
- WAL recovery и Point Runtime restore принадлежат Station Runtime; process restart принадлежит Supervisor.

### 9.2 Site / controller HA

- HA не строится на двух одновременно активных владельцах одних и тех же точек/команд.
- Active owner и standby/reserve согласуются через lease, epoch/generation fencing и проверяемое takeover condition.
- Command Engine не должен становиться единственной узкой точкой передачи всей telemetry; hot data path остаётся локальным Worker ↔ Station Runtime.
- Для двух Ethernet-связанных контроллеров допустим объектный/модульный failover: ownership может переключаться на уровне объекта/модуля при наличии подтверждённого fencing и актуального state transfer.
- RS-485 сегменты могут быть распределены между разными Stations/контроллерами; один serial bus не получает двух активных мастеров/владельцев.
- Отказ Ethernet кольца/пути, разрыв связи между контроллерами и частичная изоляция должны приводить к детерминированному выбору owner либо безопасному fenced state, не к split-brain.
- Полная HA готовность требует отдельной acceptance матрицы: link loss, partition, restart, power loss, stale lease, takeover race, return of former active, state reconciliation и физическое readback.

## 10. Legacy и миграция

- Старые Python protocol adapters/launchers и прежние driver paths сохраняются для исторического анализа, но после успешной миграции конкретного драйвера маркируются **LEGACY / NON-EXECUTING** и исключаются из production discovery/launch catalog.
- Нельзя удалять legacy до прохождения acceptance нового C Worker и доказанного rollback plan; нельзя одновременно разрешать старый и новый process owner.
- KNX Python Adapter Host и xknx path — LEGACY / NON-EXECUTING; целевой KNX runtime — C Worker только для KNXnet/IP.
- Старые архитектурные документы с Python Core Point Runtime, общим Supervisor telemetry broker или Rust protocol drivers считаются superseded там, где противоречат этому ADR.

## 11. Обязательная проверка изменений

Каждый PR, изменение кода, протокола, схемы, workflow, deployment или документации обязан:
- назвать затронутые разделы этого ADR;
- проверить ownership: Core / Supervisor / Station Runtime / Worker;
- проверить Control Plane vs Data Plane и запрет Supervisor telemetry proxy;
- проверить C Workers only policy, включая KNX;
- проверить OWN / Authority / Lease / ARB / VALID для command-related changes;
- проверить Artifact ID / Generation / stage / activate для deployment-related changes;
- проверить WAL/ACK/idempotency/recovery boundaries для persistence-related changes;
- проверить Windows + Linux и отрицательные сценарии;
- явно назвать legacy, временные обходы, незавершённые acceptance и статус готовности.

Architecture Gate должен блокировать PR без обязательной архитектурной сверки. Отметка в PR checklist сама по себе не заменяет тесты или реальную проверку diff. Нельзя объявлять pass по отсутствующему тесту.

## 12. Обязательные последующие этапы

- Довести Rust Supervisor process ownership, Worker lifecycle, watchdog, restart, fencing и Windows/Linux acceptance.
- Завершить прямой authenticated Worker ↔ Station Runtime Data Plane и отдельные per-Worker lanes.
- Завершить Station Runtime Point/Signal, FBD Scheduler, command path и durable ingress.
- Реализовать и проверить C Workers для всех протоколов, включая KNXnet/IP.
- Завершить Artifact stage/activate и Generation fencing.
- Отдельно спроектировать/принять Site HA и field hardware acceptance.

**Наличие этого ADR фиксирует обязательную целевую архитектуру, но не является доказательством, что все перечисленные функции уже реализованы.**


## 13. Текущее состояние реализации и запрет преждевременного production enablement

Нормативная архитектура описывает целевое состояние, а не утверждает его фактическую готовность. На дату 30.11.2026 в репозитории необходимо различать следующие foundation-компоненты и production boundaries:

- Исполняемый `avic-runtime-host` является Runtime Host / Rust Supervisor: Host Control, trusted Worker Registry и lifecycle процессов.
- `station_runtime.rs`, `station_ingress.rs`, `worker_ingress.rs`, `worker_payload.rs`, `worker_session.rs`, `worker_uds.rs`, `worker_named_pipe.rs` и `ingress_journal.rs` — существующие Rust foundation-модули. Сам факт их компиляции в crate `avic-system-runtime` не доказывает, что отдельный Station Runtime process boundary и production deployment уже реализованы.
- UDS/Named Pipe Worker Data Plane endpoint managers не должны запускаться внутри Supervisor как telemetry proxy. До production enablement требуется отдельный Station Runtime-owned execution boundary; Supervisor передаёт только проверенные control-plane binding snapshots (Worker ID, PID/process identity, Generation, lifecycle/readiness), не telemetry payload.
- Текущий Worker Data Plane admission остаётся foundation: C SDK/transport integration, отдельная Station Runtime ownership и полный Driver Admission Gate должны быть подтверждены для каждого Worker. Никакой драйвер не считается production-ready только по наличию parser, codec или unit tests.
- DEV349B предоставляет WAL record codec/scanner; DEV349C на текущем этапе предоставляет file-header design/codec. File writer, OS lock, durable flush, recovery/truncation и durable ACK не заявляются до фактической реализации и Linux/Windows acceptance.
- Текущий `knx_adapter.py` создаётся in-process внутри Python DriverManager и напрямую получает `core.point_runtime`; это LEGACY / NON-EXECUTING и не соответствует production target. Production target — отдельный KNXnet/IP C Worker под единым Rust Supervisor C Worker lifecycle и прямым binary bounded Data Plane ingress в Station Runtime. Rust Engineering Core owns the Driver Catalog / configuration / inventory API; any remaining Python DriverManager is transitional LEGACY / NON-EXECUTING only and is removed after consumer migration. xknx/Python Adapter Host are not allowed in production.
- До доказательства указанной границы никакой telemetry hot path, Point Runtime или WAL не включается в production через Supervisor Host process. Временный foundation-код не создаёт права на изменение целевой архитектуры.

Следующее архитектурное изменение, которое переносит Station Runtime из foundation в исполняемую подсистему, обязано определить process boundary, authenticated control binding contract с Supervisor, прямое Worker ↔ Station Runtime transport, Windows/Linux service lifecycle и failover/restart semantics до подключения production Workers.


## 14. KNX C Worker — KNXnet/IP only

KNX is a native C Worker under the same Rust Supervisor lifecycle, process identity, containment, watchdog, restart, recovery and fencing contract as every other protocol Worker. It is not a Python runner profile and does not have a separate lifecycle policy.

Supported protocol scope is limited to KNXnet/IP Tunneling and Routing/Multicast, cEMI framing, Group Address read/write and the explicitly implemented DPT set. USB/UART/TPUART/serial interfaces and knxd are outside the AVIC product scope. KNX IP Secure and Data Secure are not claimed in the first implementation; adding them requires a separate decision, key-management design and security acceptance.

Data path:
`KNX C Worker ↔ authenticated binary bounded Worker Data/Control IPC ↔ Rust Station Runtime`.

Mandatory properties:
- KNX uses the common C Worker SDK and common versioned Worker Data/Control IPC contract.
- Receive loop never waits for Point Runtime/FBD processing; per-Worker lane and Station-wide fairness/backpressure limits apply.
- Station Runtime validates Worker/Driver Instance scope, Artifact ID, Generation, Epoch, session, sequence, timestamp and quality.
- Queue overflow, dropped samples, stale data and reconnect gaps are visible; no silent loss with GOOD quality.
- Commands are accepted only through Station Runtime Command Engine; transport/protocol ACK is distinct from physical readback.
- Old Python `knx_adapter.py`, xknx and Adapter Host paths are LEGACY / NON-EXECUTING and are never production fallback.

Acceptance: malformed cEMI/KNXnet/IP frames, tunnel reconnect, routing multicast loss/duplication, sequence handling, group address/DPT codec, flood/fairness, command ACK/readback distinction, process crash/restart, containment and Windows/Linux parity. Until all applicable checks pass, KNX C Worker is not production-ready.

## 15. Worker fencing and stale process containment

PID alone is never a fencing token. Every authenticated Worker/Adapter session and every Data Plane frame binds:
- trusted Worker/Adapter ID and Driver Instance scope;
- Station ID;
- OS process identity tied to the Supervisor-owned process handle/child identity, not only a PID string;
- Artifact ID and Generation;
- monotonic Station/Worker Epoch (fencing token), unique across restart/takeover;
- session identity and monotonically checked sequence.

Station Runtime admits telemetry only for the current trusted binding and rejects stale process identity, session, Generation, Epoch or sequence. On restart/quarantine/takeover Supervisor revokes old authority, terminates and reaps the old process tree (graceful stop → bounded wait → terminate/kill → reap), and confirms exclusive resource ownership before authorizing a new process/session. Serial/socket/transport ownership is not handed to a replacement while the old process may still own it.

Commands additionally require Command Engine receipt bound to current OWN/Authority/Lease, Epoch, Generation and deadline. Worker cannot autonomously create or replay physical writes. Unknown command outcome requires reconciliation/readback before retry. Protocol/device remote fencing or transaction sequence must be used where supported and declared in capability manifest.

**Physical limitation:** if a field device does not support remote fencing, AVIC cannot retract a packet already sent beyond the host/NIC or accepted by the device. Do not claim absolute fencing for such devices. On uncertain outcome use `OUTCOME_UNKNOWN`, independent physical readback and Command Engine reconciliation; never replay non-idempotent writes blindly.

## 16. Binary bounded Worker Data Plane

The high-frequency C Worker ↔ Rust Station Runtime hot path is binary, versioned, authenticated, bounded and ABI-independent. JSON/text serialization and unbounded queues are prohibited on this path. Wire format defines explicit endian, fixed header, schema/version, strict lengths, reserved-zero checks, bounded payload, identity/generation/epoch/session/sequence and quality/timestamp semantics.

Supported local transport adapters:
- Linux UDS;
- Windows Named Pipes;
- Shared Memory / bounded ring buffer only after explicit proof of ownership, atomics, memory ordering, ACL, crash recovery, backpressure and Windows/Linux parity.

FlatBuffers, zero-copy and fixed-layout optimizations are candidates, not assumed implementation. C ABI/compiler packing must never define the wire format. Each Worker has independent lane, memory/rate ceiling and fairness budget; a slow/flooding Worker cannot block FBD or other lanes. Supervisor Control Plane transmits lifecycle/readiness and trusted binding metadata only, never telemetry payload.

Acceptance: malformed/oversized frames, invalid identity, stale Generation/Epoch, duplicate/regressed sequence, disconnect mid-frame, slow reader, queue saturation, crash recovery, flood isolation, p50/p95/p99 latency, throughput, CPU/memory bounds, soak, Windows/Linux parity. Do not claim zero-copy or deterministic latency without measured target-hardware evidence.

## 17. FBD state migration across Artifact Generation

Station Artifact manifest must declare for each stateful block: stable Block ID, block type, implementation/runtime version, state schema version and one explicit migration policy. Candidate labels for this policy are:
- `PRESERVE_COMPATIBLE` — preserve only with verified compatible type/schema;
- `MIGRATE` — run a registered deterministic, versioned migration;
- `RESET_DECLARED` — reset only when explicitly approved in the engineering artifact and audit trail.

These labels describe the required policy classes; the exact serialized enum/schema version is frozen only by the corresponding Artifact schema implementation and acceptance. No code may silently infer a reset or migration.

At stage, new Artifact is validated without modifying active state. At activate, Station Runtime takes a consistent old-generation FBD state snapshot at the commit barrier and switches Artifact ID + Generation + state atomically. No heuristic transfer by page position, display name or tag. Timer, counter, integrator, PID, latch and edge/trigger state must not silently reset or migrate. Missing/failed mandatory migrator blocks activate and leaves the old Generation active. Rollback restores only a compatible state snapshot; it never replays physical commands or external side effects.

Acceptance: preserve-compatible and each migration version, declared reset audit, missing/failed migrator, Block ID/type/schema mismatch, timer monotonic deadlines, integrator continuity, PID/latch/edge semantics, power loss during stage/activate and Windows/Linux parity.


## 18. Supervisor ↔ Station Runtime Control-to-Data Synchronization

Этот раздел нормативно определяет стык Control Plane и Data Plane. Supervisor остаётся владельцем OS process lifecycle и достоверности process identity; Station Runtime остаётся единственным владельцем допуска telemetry session, Point/Signal state и Generation admission. Ни один компонент не может единолично объявить Worker активным для всей системы.

### 18.1 Trusted Binding

Каждый binding является неизменяемой версионированной записью и включает:
- Station ID, Worker/Adapter ID, Driver Instance ID и protocol/runner profile;
- Artifact ID, Generation и монотонный Station/Worker Epoch;
- OS process identity, привязанную к Supervisor-owned process handle/child identity;
- session ID и credential/key reference с ограниченной областью действия;
- control revision, sequence baseline, capability digest и binding expiry/lease;
- lifecycle/readiness state и разрешённые resource/transport scopes.

Секреты сессионных ключей не передаются в открытом виде через общий control channel, не помещаются в telemetry payload и не выдаются Worker как полномочие самостоятельно выбирать identity. Используются OS-protected secret handles либо короткоживущие scoped credentials; ротация и отзыв имеют явные revision/epoch.

### 18.2 Handshake и активация

Нормативная последовательность:
1. Supervisor проверяет Artifact/launch descriptor, executable digest, process profile и локальные ресурсы.
2. Supervisor создаёт новую Epoch/session и отправляет Runtime `PREPARE_BINDING(revision, binding_digest, identity, Artifact ID, Generation, Epoch, capabilities)`.
3. Runtime проверяет Station/Artifact compatibility, monotonic revision, допустимость Generation/Epoch, resource budgets и отсутствие конфликтующего active owner; отвечает `BINDING_PREPARED` либо fail-closed NACK с кодом причины.
4. Только после PREPARED Supervisor запускает Worker и выполняет OS peer/process identity verification и protocol startup handshake.
5. Supervisor отправляет `WORKER_READY` с подтверждённой process identity и capability digest. Runtime проверяет binding и возвращает `BINDING_ACTIVE` только после выполнения admission policy.
6. Worker может публиковать telemetry только после получения собственной authenticated session и только при ACTIVE binding. До этого любые frames отвергаются, не получают GOOD quality и не вызывают FBD/commands.
7. Supervisor фиксирует результат в lifecycle state и наблюдаемости. Потерянный ACK разрешается только повтором идемпотентного control message с теми же revision/message ID; повтор не создаёт вторую сессию.

Сообщения control protocol минимум: PREPARE_BINDING, BINDING_PREPARED, WORKER_READY, ACTIVATE_BINDING, BINDING_ACTIVE, RENEW_BINDING, REVOKE_BINDING, BINDING_REVOKED, CONTROL_SNAPSHOT и RESYNC_REQUIRED. Все сообщения versioned, authenticated, bounded, deadline-bound, имеют monotonic revision и idempotency/message ID. Неизвестная версия/ревизия или конфликтующие сообщения — fail closed.

### 18.3 Restart, revoke и split-brain внутри узла

- При restart/quarantine Supervisor сначала запрещает новые публикации старой session и отправляет REVOKE_BINDING.
- Runtime помечает binding REVOKING/REVOKED, прекращает admission старой session и подтверждает BINDING_REVOKED.
- Supervisor выполняет graceful stop → bounded wait → terminate/kill → reap и подтверждает завершение полного process tree и освобождение эксклюзивных ресурсов.
- Только после подтверждённого revoke и reap создаётся следующая Epoch/session и начинается PREPARE нового binding.
- Старый процесс, сокет, отложенный кадр или запоздавший control message не может вернуть старый binding в ACTIVE.
- Нельзя одновременно активировать две сессии одного эксклюзивного Driver Instance/serial resource. Параллельные сессии допускаются только при явном capability/ownership manifest и доказанной независимости ресурсов.

### 18.4 Потеря и восстановление Control-to-Data канала

- Control-to-Data Sync — отдельный authenticated management IPC; он передаёт только lifecycle/readiness/binding metadata, никогда telemetry payload.
- Для каждого binding действует ограниченная lease/expiry, обновляемая Supervisor и проверяемая Runtime по monotonic clock. Просроченный binding не продлевается молча.
- При потере канала Runtime не активирует новые/изменённые bindings и не принимает неизвестные Generation/Epoch. Уже активные bindings могут работать только до истечения последней подтверждённой lease и только в пределах заранее принятой автономной политики.
- После expiry Runtime переводит затронутые источники в соответствующее состояние качества/freshness, блокирует команды, зависящие от недостоверных источников, и не выдаёт GOOD для новых samples.
- После восстановления канала выполняется CONTROL_SNAPSHOT/RESYNC с полной сверкой revision, process identity, Epoch, Artifact ID, Generation и session. Продолжение по одному heartbeat или PID запрещено.
- Supervisor недоступен — Station Runtime не начинает самостоятельно управлять OS process lifecycle; Runtime сохраняет автономное исполнение только для уже валидированных локальных bindings в пределах lease/policy.

Acceptance: потеря канала до/после PREPARE, потеря каждого ACK, reorder/duplicate/stale revision, Supervisor crash, Runtime crash, process zombie, PID reuse, delayed old frame, expiry, reconnect/resync, Epoch rollback и simultaneous activation race. Проверки обязательны на Windows и Linux.

### 18.5 Session key establishment, rotation and revocation

Сессионная аутентификация является обязательной частью Control-to-Data и Worker Data IPC; PID, локальный адрес сокета или знание Station ID сами по себе не являются доказательством подлинности.

- Supervisor и Station Runtime взаимно аутентифицируются через доверенную локальную идентичность узла и защищённый IPC endpoint. На Windows обязательна проверка OS peer identity/ACL для Named Pipes; на Linux — peer credentials и права UDS. Сетевой/удалённый control channel, если появится, требует отдельного взаимно аутентифицированного TLS профиля.
- Сессионный ключ создаётся для конкретной пары Station ID + Worker ID + Driver Instance ID + Artifact ID + Generation + Epoch + Session ID. Ключи разных Worker/session не переиспользуются; ключ не выбирается самим Worker.
- Предпочтительный механизм — OS-protected secret handle или короткоживущий credential, доставленный через защищённый локальный механизм. Запрещены открытые ключи/секреты в argv, environment variables, обычных логах, crash dumps, telemetry и общедоступном control payload.
- Handshake включает обе стороны, nonce/challenge, подтверждение владения credential, transcript binding ко всем identity/revision/generation/epoch полям, алгоритмическую версию и защиту от replay. Повтор handshake с тем же message ID идемпотентен; повторное использование nonce/session запрещено.
- После успешного handshake Runtime выдаёт/активирует scoped session capability с минимальными правами: отдельные разрешения на telemetry publish, command receive и health/control response. Worker не получает право менять binding, Generation, Epoch или самостоятельно создавать новые сессии.
- Ключи имеют key ID, срок действия и revision. Ротация выполняется make-before-break только через подтверждённый новый handshake; после переключения старый ключ/Session ID немедленно отзывается на Runtime стороне. При сомнении, потере control channel или ошибке проверки — fail closed.
- REVOKE_BINDING отзывает session capability до завершения process teardown. Запоздавшие пакеты со старым key ID, Session ID, Epoch или Generation отвергаются и учитываются в security diagnostics; они не обновляют point quality и не доходят до Command Engine.
- Секреты и временные credentials очищаются из доступной Worker памяти при revoke/exit настолько, насколько позволяет платформа; секреты никогда не сохраняются в Worker-owned files. Audit фиксирует key ID/revision и причину ротации/отзыва, но не секретное содержимое.

Acceptance: peer identity spoofing, неверный ACL/UDS credential, replay handshake, повтор nonce, cross-worker key reuse, session/key expiry, rotation race, revoke race, delayed packet under old key, generation/epoch mismatch, process crash during rotation и проверка отсутствия секретов в argv/env/logs/dumps. Выполнять на Windows и Linux.

### 18.6 Канонический envelope Control-to-Data

Каждое сообщение Supervisor ↔ Station Runtime несёт единый versioned envelope. Поля обязательны, если для конкретного message type явно не указано обратное:

- `protocol_version`, `message_type`, `message_id` (идемпотентный UUID), `correlation_id`, `control_revision`;
- `station_id`, `worker_id`, `driver_instance_id`, `artifact_id`, `generation`, `epoch`, `session_id`;
- `issued_at` только для аудита, `deadline_monotonic`/lease budget для исполнения, `sequence` и `key_id`;
- `payload_length`, `capability_scope`, `binding_digest`, `capability_digest`, `auth_proof`.

Envelope имеет строгий максимальный размер, schema validation, bounded decode и запрет неизвестных критических полей/версий. Поля identity не могут переопределяться содержимым payload. `issued_at` не используется для fencing/timeout; authoritative timeouts используют monotonic clock. Любое сообщение, не прошедшее проверку размера, версии, схемы, подписи/MAC, sequence, deadline или identity tuple, отвергается до изменения binding state.

Control message sequence монотонен в пределах session/revision. Дубликат того же `message_id` с тем же digest возвращает сохранённый результат без повторного side effect; тот же ID с иным digest — security/protocol violation. Out-of-order, stale revision, stale Generation/Epoch, unknown key ID и replayed nonce — fail closed с отдельной диагностикой.

### 18.7 Двухсторонняя активация, fencing и failure matrix

Единая активация состоит из двух независимых подтверждений: Supervisor подтверждает OS process identity и запуск процесса; Runtime подтверждает binding/session admission и Generation policy. `WORKER_READY` не означает `BINDING_ACTIVE`; только подтверждённый `BINDING_ACTIVE` разрешает Worker Data Plane traffic в рамках выданных capability scopes.

Нормативные состояния binding: `ABSENT → PREPARING → PREPARED → STARTING → AUTHENTICATING → ACTIVE → REVOKING → REVOKED`. Ошибка/timeout в любой фазе переводит binding в `FAILED` или `REVOKED`; переход обратно в ACTIVE возможен только через новый revision и новую Epoch/Session. Запрещены неявные переходы, auto-resume после lease expiry и повторное использование прежней Session ID.

При одновременном restart Supervisor/Runtime выполняется resync по полному `CONTROL_SNAPSHOT`; локальные кэши не считаются источником истины для чужого процесса. Если Runtime потерял durable/authoritative binding state, все не доказанные активными сессии закрываются fail-closed и проходят новый handshake. Если Supervisor потерял process handle/identity, PID lookup сам по себе не восстанавливает доверие: процесс изолируется/terminates, binding revokes, затем создаётся новая Epoch.

Обязательная fault matrix для Windows и Linux: потеря каждого control ACK; duplicate с тем же и другим digest; reorder; stale revision/Generation/Epoch; PID reuse; process handle invalidation; forged peer credentials; wrong SID/UID; invalid MAC; replay nonce; unknown key ID; key expiry; rotation collision; revoke while telemetry/command frame in flight; Runtime restart между PREPARE и ACTIVE; Supervisor restart после запуска Worker; lease expiry при разрыве IPC; split-brain попытка второго owner; oversized/malformed envelope. Для каждого случая тест фиксирует ожидаемый fail-closed state, отсутствие telemetry admission/command dispatch и audit diagnostic.

### 18.8 Authenticated Binary Control Frame v1

После установления session key весь Supervisor ↔ Station Runtime control traffic использует версионированный бинарный envelope `AVCS` v1. Это control plane; telemetry payload не пересылается через Supervisor. Data Plane frames имеют отдельный контракт и не наследуют этот codec автоматически.

Обязательные поля envelope: message type, уникальные `message_id` и `correlation_id`, `control_revision`, session-local `sequence`, `deadline_monotonic_ns`, Station/Worker/Driver Instance/Artifact IDs, Generation, Epoch, Session ID, key ID, capability digest и ограниченный message-specific payload. Wire format использует network byte order, явные длины строк/полей, зарезервированные flags должны быть нулевыми, trailing bytes запрещены.

Кадр закрывается HMAC-SHA256, вычисленным session key по domain separator, transcript digest и точным байтам canonical envelope без MAC. До разбора и применения полей получатель проверяет MAC; затем проверяет размер, версию, message type, schema, key ID, deadline и полное совпадение identity tuple с `SessionContext`. `control_revision` не может быть меньше negotiated revision; дальнейшая монотонность проверяется registry.

Лимиты v1: полный frame не более 64 KiB, payload не более 48 KiB, каждый identity/key string не более 128 bytes. Превышение лимита, неизвестная версия/type, ненулевые reserved flags, неверная MAC, identity mismatch, истёкший monotonic deadline, malformed UTF-8, truncated frame и trailing bytes приводят к fail-closed без side effect.

Message types v1: `PREPARE_BINDING`, `BINDING_PREPARED`, `WORKER_READY`, `WORKER_READY_ACCEPTED`, `ACTIVATE_BINDING`, `BINDING_ACTIVE`, `RENEW_BINDING`, `LEASE_RENEWED`, `REVOKE_BINDING`, `BINDING_REVOKING`, `BINDING_REVOKED`, `CONTROL_SNAPSHOT`, `RESYNC_REQUIRED`. Runtime response carries a fresh `message_id`, `correlation_id` equal to the request `message_id`, an independent monotonic outbound sequence, the same Station/Worker/Driver/Artifact/Generation/Epoch/Session/capability scope and a new bounded monotonic deadline. Responses are signed with the session key. Повторный `message_id` должен быть идемпотентен только при полном совпадении canonical digest; reuse с иным содержимым является protocol/security violation.

**Implementation boundary:** `control_protocol.rs` реализует transport-agnostic encode/decode codec, session identity check, deadline/size validation и HMAC verification. Он экспортируется из crate и покрывается unit tests. Это не доказывает, что codec уже подключён к Windows Named Pipes/Linux UDS, HostControlRuntime или C Worker Data Plane. Handshake challenge/proof transport, replay/idempotency store, typed payload decoders, dispatch в `ControlBindingRegistry` и OS-protected SecretStore handoff остаются отдельными integration gates.


### 18.9 Pre-session HELLO / CHALLENGE / FINISH / CONFIRM

### 18.10 Station Runtime control owner и stream framing

Все компоненты Station Runtime должны использовать один process-scoped `StationMonotonicClock`; создание независимой временной шкалы для lease, point freshness, Startup Grace и control IPC запрещено. Clock создаётся при bootstrap Station, до загрузки per-dependency readiness policies, и передаётся всем подсистемам через общий handle.

Control Plane transport использует отдельный bounded byte-stream framing поверх AVCS v1: 4-byte unsigned big-endian length prefix, длина включает полный authenticated AVCS frame; ноль, превышение 64 KiB, неполный prefix/body или truncated stream — protocol error. После снятия framing AVCS codec обязан проверить HMAC и все identity/deadline/replay правила до side effect.

`StationRuntimeControlService` является отдельным single-writer owner queue для `StationRuntime` и не объединяется с `HostControlRuntime`:
- очередь строго bounded: 128 запросов; каждый входной frame ≤ 64 KiB, следовательно worst-case queued frame memory ограничена 8 MiB;
- transport adapter вызывает `StationRuntimeControlClient.submit`; очередь full немедленно возвращает `QueueFull`, не принимает сообщение и не потребляет sequence;
- owner thread берёт monotonic timestamp из одного injected `StationMonotonicClock`, применяет lifecycle message и возвращает подписанный ACK с correlation ID; этот же clock handle передаётся telemetry ingress, FBD scheduler, Startup Grace и другим Runtime consumers;
- timeout вызывающего клиента может произойти после admission и не доказывает, что side effect не выполнен. Повторяется только тот же frame/message ID/digest; replay guard возвращает duplicate результат;
- shutdown атомарно закрывает admission для новых submit через все ранее выданные client clones, затем ставит sentinel в bounded queue; уже принятые запросы дренируются до sentinel, после чего join подтверждает завершение owner thread. Новый submit после закрытия возвращает `Stopped`.

Эта очередь — control-plane mailbox, не data-plane path: через неё запрещены telemetry batches, FBD/Command payload, WAL и Worker process start/stop. Rust Supervisor остаётся единственным владельцем C Worker lifecycle, Station Runtime — владельцем binding admission и Point/Signal data plane.

**OS transport implementation boundary:**

- **Linux UDS — implemented slice:** `station_control_uds.rs` uses a separate Station Control socket path, `SO_PEERCRED` UID/GID allowlist, protected parent directory (0710), socket mode 0660, inode-safe cleanup, fixed worker pool (1..=32), bounded connection queue and absolute per-connection I/O deadline. It routes only AVCS frames through `StationRuntimeControlClient`.
- **Windows Named Pipe — implemented slice:** `station_control_named_pipe.rs` uses a separate `avic-station-control-` pipe prefix, explicit DACL for Runtime SID + allowed client SIDs, `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, post-write client token impersonation/SID verification, overlapped deadline-bound I/O and fixed 1..=16 workers. It routes only AVCS frames through `StationRuntimeControlClient`.
- These adapters are separate from Host Control UDS/Named Pipe endpoints (Rust Engineering Core / Deployment Manager → Supervisor). Those endpoints retain their existing JSON Host Control protocol and are not reused for Station Runtime Control.
- `StationRuntimeNode` is added as the lifecycle wrapper for this in-process slice: it starts the Station Runtime owner plus one platform endpoint, stops accepting new requests, joins endpoint workers, then shuts down the Runtime owner. It is not the AVIC Runtime Host bootstrap and does not load or verify Artifacts, SecretStore credentials or durable Epoch state.

**Still not integrated in production bootstrap:** Runtime Host does not yet create `StationRuntimeNode` from a verified/activated Artifact, load its trusted binding/capability manifest and SecretStore scoped key, run the pre-session AVCH handshake, register the resulting session key into StationRuntime, and own start/stop/recovery of the matching Station Control endpoint. The present Linux/Windows transport tests exercise the endpoint and Runtime owner in one test process; separate-process launch/restart/credential-handoff acceptance remains mandatory. Do not mark the Supervisor ↔ Station Runtime channel production-ready until bootstrap, OS-protected secret handoff, persistent Epoch/replay state and cross-process fault tests are complete.


До post-handshake `AVCS` control frames Supervisor и Runtime устанавливают scoped session key отдельным бинарным handshake `AVCH` v1. Он взаимно аутентифицирует владение scoped secret и привязывает transcript к полному `SessionContext`.

1. `HELLO`: Supervisor передаёт `key_id`, Station/Worker/Driver Instance/Artifact/Generation/Epoch/Session/Control Revision/protocol version и свежий `supervisor_nonce`.
2. `CHALLENGE`: Runtime сверяет разрешённую identity scope, генерирует собственный `runtime_nonce` и возвращает `key_id`, transcript digest и HMAC-SHA256 proof Runtime.
3. `FINISH`: Supervisor проверяет Runtime proof в constant time, затем возвращает transcript digest и отдельный HMAC-SHA256 proof Supervisor.
4. `CONFIRM`: Runtime проверяет proof Supervisor, записывает transcript в bounded replay guard, выводит session key и возвращает MAC под этим ключом. Supervisor проверяет MAC и только после этого передаёт session key в следующий binding stage.

Ключ выводится domain-separated HMAC-SHA256 из scoped secret и полного transcript, включающего оба nonce и все identity/revision/generation/epoch поля. `key_id` выбирается доверенным SecretStore/Deployment owner, не Worker. Secret bytes не включаются в handshake frame и очищаются из временной памяти через zeroize.

Формат `AVCH` v1: magic/version/message type/body length, затем строго типизированные поля сообщения; network byte order, длины строк ограничены 128 bytes, полный frame ≤ 4 KiB, обязательная проверка точной длины и запрет trailing bytes. Неизвестные типы/версии, нулевые nonce, неверный key ID, proof/transcript mismatch и malformed frame приводят к fail closed.

Replay guard bounded и in-memory. Он предотвращает повтор transcript в пределах жизненного окна процесса; durable монотонное выделение Epoch/Session identity остаётся обязанностью Supervisor. После crash/restart нельзя возобновлять прежнюю сессию по одному heartbeat/PID: создаются новая Epoch/Session и новый handshake.

**Implementation boundary:** `session_handshake.rs` реализует бинарные codecs четырёх сообщений, Supervisor/Runtime handshake state machines, mutual HMAC proof, transcript-bound key derivation, bounded replay guard и подтверждение session key. Модуль не открывает IPC и не читает SecretStore. Подключение к Named Pipes/UDS, защищённая доставка scoped secret, persistent anti-replay/Epoch store, ключевая ротация make-before-break и переход в `BINDING_ACTIVE` остаются отдельными integration gates.

## 19. Cold Start, автономный запуск и Last-Known-Good Artifact

Будущий контроллер обязан запускать локальную Station без доступности центрального Rust Engineering Core / Deployment Manager.

- OS service manager запускает Rust Supervisor при загрузке ОС. Supervisor не ждёт центральный Rust Engineering API или сеть Engineering Plane для старта локальной станции.
- Локальный protected deployment store содержит подписанный activation manifest, active Artifact ID/digest/Generation, совместимый Runtime/Worker manifest и отдельный Last-Known-Good (LKG) Artifact reference.
- Supervisor проверяет manifest signature, digest, Station identity, anti-rollback revision, runtime compatibility и наличие всех обязательных файлов до старта Station Runtime.
- Station Runtime восстанавливает своё состояние/WAL и подтверждает readiness; Worker launch выполняется только после восстановления Runtime и успешного Control-to-Data binding handshake.
- Stage нового Artifact не изменяет active/LKG. Activate публикует manifest через атомарную commit protocol; после power loss выбирается только целиком committed manifest, не частичная смесь файлов.
- Новая Generation проходит ограниченный boot health window: Runtime readiness, обязательные bindings, WAL recovery, scheduler progress, resource ceiling и отсутствие критических crash loop. Пороговые значения — версионированная конфигурация профиля, не неявные константы.
- Если новая Generation не достигает readiness в установленный бюджет попыток/времени, Supervisor инициирует fenced rollback к последнему совместимому LKG. Rollback не replay-ит команды и не восстанавливает несовместимое FBD state; при невозможности безопасного возврата система остаётся в fail-closed recovery state.
- LKG обновляется только после успешного acceptance активированной Generation и явного commit, не при простом stage/start.
- Все переходы boot/stage/activate/rollback журналируются локальным audit/recovery record; отсутствие или повреждение manifest не разрешает запуск неподтверждённого Artifact.

Acceptance: power loss на каждом шаге stage/activate/manifest publish, Core offline, missing/corrupt signature, digest mismatch, incompatible Runtime, WAL recovery failure, crash loop, LKG incompatible, rollback interruption, Windows Service startup и Linux service startup.

## 20. Telemetry Admission, event reliability и overload control

### 20.1 Разные классы данных

Admission policy обязана различать:
- **state telemetry** — текущее значение, для которого допустимы deadband/coalescing при сохранении последнего состояния и явной freshness;
- **event/alarm** — дискретное событие, изменение состояния которого нельзя молча объединять или терять;
- **command feedback/readback** — отдельный поток подтверждения физического результата, не смешиваемый с telemetry ACK;
- **diagnostic/health** — состояние транспорта/Worker/Runtime, с отдельными лимитами и приоритетом.

### 20.2 VOLATILE_ACCEPTED и гарантии событий

- Worker Data Plane v1.0 `VOLATILE_ACCEPTED` остаётся неизменным: он не подтверждает durable storage и не гарантирует сохранность после аварийного завершения Station Runtime.
- Для state telemetry допускается повторное получение следующего опроса; потеря sample всё равно отражается sequence gap/freshness/quality.
- Для критических event/alarm нельзя заявлять гарантированную доставку при одном только VOLATILE_ACCEPTED.
- Будущий reliable-event contract должен быть отдельной версией: стабильный Event ID/idempotency key, source sequence, retry semantics, durable Runtime receipt только после WAL durable flush и atomic event/sequence publication, дедупликация и bounded replay.
- До принятия и реализации этого контракта Worker должен сохранять возможность повторной доставки в пределах возможностей источника/протокола. Если источник не поддерживает event retention/replay и отдельный durable receipt, гарантия отсутствия потери явно НЕ ПОДДЕРЖИВАЕТСЯ; система показывает этот limitation, не имитирует надёжность.
- Нельзя вводить второй независимый telemetry WAL в Worker или Supervisor. Любой source-side durable event retention должен быть частью самого источника/его утверждённого протокольного механизма, а не скрытым вторым PointStore.
- Alarm Journal, telemetry WAL, audit journal и command lifecycle остаются разными доменами с разными гарантиями.

### 20.3 Admission fairness, rate limits и deadband

Перед WAL и FBD выполняется bounded admission:
- per-Worker item/byte/rate budget плюс общий Station CPU/memory/WAL/FBD ceiling;
- per-point deadband, minimum update interval и coalescing только для state telemetry, с сохранением последнего значения и счётчиков подавленных samples;
- event/alarm frames не coalesce/drop как обычная аналоговая телеметрия; при saturation применяются backpressure/retry/explicit overflow fault и source reliability policy;
- fair scheduler не позволяет одному noisy Worker/Point monopolize ingress, WAL или FBD;
- overload приводит к явному quality/freshness degradation, gap counters и диагностике; GOOD при скрытом drop запрещён;
- FBD scheduler имеет bounded work budget, deadline/overrun monitoring и изоляцию задач; ingress flood не может бесконечно наращивать очередь пересчёта;
- при исчерпании WAL/storage capacity применяется bounded backpressure и explicit degraded/fail-closed policy, не unbounded RAM queue и не silent data loss.

Rate/deadband настройки типизированы, версионированы, ограничены инженерными диапазонами и входят в Artifact digest. Worker-side protocol filtering разрешается только как оптимизация, не заменяющая авторитетный Runtime admission policy и не скрывающая события.

Acceptance: 1 kHz noisy point, burst/flood, slow WAL, disk full, scheduler overrun, simultaneous multi-worker load, event storm, deadband boundary, coalescing accounting, backpressure, sequence gap and recovery. Измерять throughput, p50/p95/p99 latency, queue depth, CPU/RAM and fairness на Windows/Linux и целевом hardware.

## 20.4 Нормативная классификация потоков и disk ownership

| Класс потока | Примеры | Буфер C Worker | Семантика | Восстановление |
|---|---|---|---|---|
| Polling | Modbus, BACnet polling, SNMP polling | Один кадр/ограниченный snapshot | `VOLATILE_ACCEPTED` | Communication Failure/Stale по timeout; полный или policy-defined re-poll после reconnect |
| Event / CoV | KNX, BACnet CoV, SNMP TRAP/INFORM, IEC-104 (будущий scope) | Bounded RAM ring buffer с item/byte limits | `VOLATILE_ACCEPTED` | Overflow → Buffer Overflow/Uncertain/gap; replay только при поддержке источника |
| Uplink / Federation | MQTT Sparkplug B, Station Sync | Минимальный bounded network buffer | `TRANSPORT_ACCEPTED` + `STORAGE_DURABLE_ACK` | Replay из локального Runtime WAL/Outbox, дедупликация на приёмнике |

**Disk ownership — обязательный инвариант:** только Rust Station Runtime владеет дисковым WAL, historian, alarm/event journal, retention, compaction, storage quotas и flash-wear policy. Ни C Worker, ни Rust Supervisor не имеют собственного protocol spool, telemetry WAL, event WAL или долговременного retry storage. C Workers — bounded stateless/in-memory процессы; Supervisor — lifecycle/control plane, не data persistence layer.

Для polling потеря связи приводит к Communication Failure/Stale по timeout и freshness policy; после reconnect требуется успешный re-poll до восстановления GOOD. Для event/CoV Worker использует только ограниченный RAM ring; overflow обязан быть видимым через quality/diagnostics/counters. `VOLATILE_ACCEPTED` не обещает durable receipt. Uplink применяет Outbox contract из раздела 4.4.

Исключение: временные credential/certificate/config files, если они обязательны для протокольного стека и управляются SecretStore/Deployment policy, не являются data spool и не могут хранить telemetry/events.

Acceptance для всех классов: отсутствие worker-owned WAL/spool; ограничения RAM по item/byte; polling disconnect/re-poll; event ring overflow и gap reporting; uplink replay/dedup/durable ACK; restart/crash; disk full и flash quota policy в Runtime. Тесты подтверждают, что Worker не пишет данные на диск для восстановления телеметрии/событий.

## 21. KNX C Worker containment и протокольная область

KNX — обычный изолированный C Worker под теми же lifecycle, identity, IPC, resource, restart и fencing правилами, что BACnet/Modbus/SNMP.

- Протокол: только KNXnet/IP Tunneling и Routing/Multicast.
- USB/UART/TPUART/serial и knxd не входят в поддерживаемый scope.
- Supervisor применяет стандартные Windows Job Object и Linux cgroup v2 containment profiles, resource ceilings и restart-loop quarantine.
- KNX receive loop не блокируется Point Runtime/FBD; используются bounded queues, fairness, backpressure и quality/freshness diagnostics.
- KNX IP Secure и Data Secure не заявляются поддерживаемыми до отдельного решения, реализации key management и security acceptance.
- Acceptance включает malformed cEMI/KNXnet/IP frames, tunnel reconnect, routing multicast loss/duplication, sequence handling, group address/DPT codec, flood/fairness, crash/restart, command ACK/readback distinction и Windows/Linux containment.

## 22. Generation Warm-up, Startup Grace и безопасное восстановление

Глобальный запрет всех аварий/команд до первого опроса всех Worker запрещён: он может скрыть реальную аварию или навсегда задержать станцию из-за необязательного сегмента.

Вместо этого обязательны:
- Dependency Readiness Graph в Artifact: каждая FBD task, alarm rule и command path объявляет обязательные Point/Worker dependencies и readiness policy.
- Состояния Generation: STAGED → ACTIVATING → WARMING → READY либо DEGRADED/ROLLBACK; Worker binding имеет независимые PREPARED/STARTING/ACTIVE/STALE/REVOKED состояния.
- Для каждой точки Runtime различает initial/unknown, GOOD, UNCERTAIN, STALE и BAD; первый валидный sample не превращает всю станцию в READY автоматически.
- Startup Grace Period ограничен по времени и применяется только к явно перечисленным transient startup diagnostics. Коммуникационные отказы, реальные BAD состояния, hardware interlocks и configured critical alarms не подавляются.
- FBD tasks запускаются по готовности их собственных зависимостей. Невалидный/устаревший вход блокирует управляющее воздействие согласно типизированной safety policy; он не подменяется нулём, предыдущим значением или GOOD.
- Command Engine проверяет Generation READY для конкретного command dependency set, quality/freshness, lease, arbitration и interlocks. Команда, требующая неготового источника, отклоняется с причиной; независимые безопасные функции могут продолжать работу.
- Alarm evaluation использует явные quality/startup semantics: communication-loss и safety alarms доступны сразу; только доказанные переходные startup conditions могут быть suppressed с audit trail и временем окончания suppression.
- Warm-up completion требует валидных samples/feedback по всем обязательным зависимостям, scheduler progress и успешного binding state; optional dependencies не блокируют READY, но остаются видимыми DEGRADED.
- Rollback и повторный warm-up не сбрасывают таймеры/PID/integrator/latch state без объявленной migration policy и не replay-ят физические команды.

Acceptance: один обязательный Worker недоступен, optional Worker недоступен, stale/uncertain/bad input, sensor short/open circuit, startup transient, active safety alarm during boot, FBD dependency graph cycles, delayed first poll, warm-up timeout, command during warming, partial generation activation and rollback. Проверять отсутствие ложного GOOD и отсутствие опасного command dispatch.

### 22.2 Binding ↔ Readiness integration contract

Startup Grace не является таймером Supervisor и не управляет запуском/остановкой OS processes. Supervisor сообщает Runtime только проверенные lifecycle facts: process identity, Worker READY/exit, binding revision, Artifact ID, Generation, Epoch и session lifecycle. Решение о readiness, качестве Point/Signal, запуске FBD task, alarm evaluation и допуске команд принимает исключительно Station Runtime.

При `BINDING_ACTIVE` Runtime связывает binding с dependency nodes из подписанного Artifact manifest. Worker READY без свежих валидных samples оставляет соответствующие dependencies в `WAITING_FOR_FIRST_VALID_SAMPLE`; один только heartbeat не делает Point GOOD. Каждый принятый sample должен совпадать по Station/Worker/Driver/Artifact/Generation/Epoch/Session и проходить sequence/freshness/quality validation до обновления Point Runtime.

При `BINDING_REVOKED`, lease expiry, Worker exit или смене Generation Runtime атомарно инвалидирует относящиеся к binding samples и command capabilities, пересчитывает dependency graph и применяет per-dependency fail action. Запоздавшие frames старой Session не могут восстановить GOOD или READY. Повторное включение зависимости требует новой активной binding и нового валидного sample.

FBD Scheduler, Alarm Engine и Command Engine используют один и тот же versioned readiness snapshot от Runtime, а не три независимые трактовки состояния. Snapshot включает Artifact ID, Generation, readiness revision, dependency states, quality/freshness, suppression state/deadline и причины DEGRADED. Любой потребитель обнаруживает несовпадение revision/Generation и fail-closed для затронутого действия.

Startup Grace Gate считается закрытым только после integration tests с реальным Supervisor ↔ Runtime IPC и подключёнными scheduler/alarm/command paths. Unit tests изолированного `startup_grace.rs`, mock binding или тестовый таймер не засчитываются как integration acceptance. Обязательные сценарии: first sample before/after grace expiry; Worker READY without sample; stale/old-generation sample; revoke while task runs; mandatory vs optional dependency; safety alarm during warm-up; command during WARMING; Generation rollback/restart; dependency graph revision mismatch; отсутствие deferred command execution.

### 22.1 Per-dependency startup policy и конечный автомат

Startup Grace задаётся в подписанном Artifact manifest отдельно для каждой точки/сигнала, alarm rule и command/FBD dependency set. У каждой политики явно указаны: `required|optional`, допустимые initial qualities, freshness limit, timeout budget, список подавляемых transient startup diagnostics, разрешённые функции до готовности и fail action по timeout. Неопределённые/отсутствующие поля не получают permissive defaults.

Нормативный порядок Generation: `STAGED → ACTIVATING → WARMING → READY` либо `DEGRADED` / `ROLLBACK`. Для каждой зависимости: `UNINITIALIZED → WAITING_FOR_FIRST_VALID_SAMPLE → READY`, либо `STALE|UNCERTAIN|BAD|TIMED_OUT`. Состояние READY достигается только после валидного sample, допустимого source identity/generation/sequence и freshness проверки.

- Grace timer запускается по monotonic clock при входе конкретной Generation/dependency в WARMING; смена wall clock/NTP не может продлить или обнулить его.
- Suppression действует только на перечисленные transient startup alarm conditions, имеет deadline и audit record (Artifact/Generation, rule, start/end, причина). Время истечения снимает suppression автоматически; бесконечная/неограниченная suppression запрещена.
- Communication Failure, BAD/UNCERTAIN quality, hardware fault, safety interlock, sensor short/open circuit и явно critical alarm не подавляются grace policy. Событие остаётся видимым даже если зависимая FBD task ещё не готова.
- При недоступности обязательной зависимости управляющий путь переходит в объявленное fail action (например, inhibit command / safe-state request по проектной safety policy); последнее значение не становится автоматически GOOD и не используется как валидный feedback.
- Optional dependency может оставить Generation в DEGRADED, но не блокирует независимые функции. Список degraded dependencies и влияние на FBD/alarm/command paths доступны диагностике.
- Команды, созданные во время WARMING, не ставятся в скрытую очередь для позднего исполнения. Они отклоняются с конкретной причиной, если их dependency set не READY; повторная отправка требует нового решения Command Engine и нового Command ID.
- Timeout обязательной зависимости вызывает policy-defined DEGRADED/ROLLBACK или fail-safe mode; не допускается автоматически объявлять всю станцию READY ради обхода ошибки.
- Повторный warm-up после restart/revoke начинается с повторной валидации binding и свежести данных. Сохранённые FBD state/timers/latches восстанавливаются только по объявленной migration policy; физические команды не replay-ятся.

Acceptance: wall-clock jump, monotonic timeout, grace expiry, обязательная и optional dependency, startup alarm versus genuine safety alarm, stale first sample, old-generation sample, duplicate/out-of-order sequence, command submitted during WARMING, timeout/rollback, restart during grace и доказательство отсутствия скрытого command queue.

## 23. Расширение обязательных Architecture Gates

Все изменения в Supervisor, Station Runtime, Worker SDK/driver, ingress/WAL, command path, deployment, FBD scheduler, KNX C Worker, alarms и startup lifecycle обязаны проходить следующие дополнительные ворота. Это дополняет, а не заменяет раздел 11.

1. **Control-to-Data Sync Gate:** binding authority, revision, Epoch, session, lease, process identity, handshake, revoke, resync и loss-of-control behavior определены и протестированы.
2. **Durability / Event Gate:** отдельно указаны гарантии state telemetry, event/alarm, audit и commands; `VOLATILE_ACCEPTED` не назван durable; event loss/replay/idempotency явно проверены.
3. **Command Outcome Gate:** QUEUED/SENT/PROTOCOL_ACK/READBACK_CONFIRMED/OUTCOME_UNKNOWN разделены; неизвестный результат не вызывает blind replay.
4. **Cold Start / Recovery Gate:** локальный signed active manifest, LKG, power-loss atomicity, boot health, rollback и Core-offline operation проверены.
5. **Overload / Fairness Gate:** per-Worker/per-point budgets, Station ceiling, deadband/coalescing policy, event priority, WAL/FBD backpressure и overload diagnostics проверены.
6. **KNX Containment Gate:** Windows Job Object/Linux cgroup, memory/CPU/fd limits, Worker memory/CPU/fd ceiling and OOM containment и restart-loop policy проверены.
7. **Generation Warm-up Gate:** dependency readiness, quality/freshness, bounded grace, alarm suppression scope, command inhibition and state migration checked.
8. **Cross-platform Gate:** Windows и Linux проходят negative, crash, restart, power-loss, race, soak и target-hardware acceptance; результат привязан к exact commit SHA.
9. **Implementation Truth Gate:** каждый пункт маркируется SPECIFIED / IMPLEMENTED / TESTED / ACCEPTED. ADR text, mock tests или CI compilation сами по себе не доказывают production readiness.

PR не может пройти Architecture Gate, если обязательная проверка не выполнена, не применима с обоснованием или отсутствует тестовое доказательство. Неприменимость должна быть явно объяснена в PR body и подтверждена reviewer; пустой checkbox и формальная отметка не заменяют acceptance. Нельзя включать production path на основании только спецификации.

## 24. Статус новых требований

На момент внесения этого дополнения:
- Control-to-Data Sync protocol: **SPECIFIED**, implementation/acceptance pending.
- Cold Start/LKG autonomous recovery: **SPECIFIED**, implementation/acceptance pending.
- Reliable event receipt/replay beyond Worker Data Plane v1.0: **SPECIFIED as future contract**, implementation pending; v1.0 remains VOLATILE_ACCEPTED.
- Admission rate/deadband/event overload policy: **SPECIFIED**, implementation/measurement pending.
- KNX OS resource containment: **SPECIFIED**, implementation/Windows+Linux acceptance pending.
- Generation Warm-up/Dependency Readiness: **SPECIFIED**, implementation/acceptance pending.

Ни один из этих пунктов не объявляется реализованным данным ADR change. Production enablement остаётся запрещённым до соответствующих implementation and acceptance gates.

SNMP также реализуется как отдельный C Worker.
Rust Engineering Core является Engineering Plane; Python остаётся только временным migration/compatibility legacy до удаления всех production consumers и не запускает протокольные драйверы.
SNMPv1/v2c read-only polling — первый функциональный этап; SNMPv3 USM authPriv обязателен как целевой security этап. SET запрещён до Command Engine integration. Trap/Inform требуют отдельной durable event receipt policy.

### 24.1 Implementation truth — Supervisor / Runtime seam

Нормативная архитектура выше является целевым контрактом. Фактическое состояние текущего Rust crate `rust/avic-system-runtime` на момент проверки следует трактовать отдельно:

- **Частично реализовано:** `ControlBindingRegistry` обеспечивает monotonic control revision, per-driver Epoch increase, exclusive Driver Instance reservation, PREPARED/READY/ACTIVE lifecycle, lease expiry/renewal, revoke и release только после подтверждённого process reap.
- **Частично реализовано:** Linux UDS проверяет kernel `SO_PEERCRED`; Windows Named Pipe проверяет client PID и impersonated SID/ACL. Worker Data endpoints проверяют OS peer identity, Worker ID, Generation и telemetry sequence/replay. Это OS-level local peer authentication, а не криптографическая session-key protocol.
- **Реализован как изолированный primitive, но не интегрирован:** `session_auth.rs` использует audited `hmac` crate для HMAC-SHA256 mutual proof, `getrandom` для OS CSPRNG nonce generation, transcript binding к Station/Worker/Driver/Artifact/Generation/Epoch/Session/Control Revision, session-key derivation, key ID checks, constant-time proof comparison, bounded in-memory replay guard и `zeroize` для derived key material. Scoped secret поступает извне; модуль не открывает IPC, не вызывает SecretStore и не активирует binding.
- **Добавлен pre-session handshake state machine:** `session_handshake.rs` реализует бинарные `AVCH` v1 frames `HELLO/CHALLENGE/FINISH/CONFIRM`, Supervisor/Runtime exchange, mutual HMAC proof, transcript-bound session-key derivation, session-key confirmation и bounded replay guard. Scoped secret передаётся вызывающим компонентом; модуль не открывает IPC и не обращается к SecretStore.
- **Расширен изолированный security primitive:** `SessionKeyMaterial` теперь вычисляет и проверяет session-scoped HMAC-SHA256 MAC для точных frame bytes и связывает MAC с transcript digest; generic primitive ограничивает входной frame 1 MiB. Это primitive, а не подключённая защита IPC.
- **Добавлен Control Plane codec primitive:** `control_protocol.rs` реализует бинарный `AVCS` v1 envelope, HMAC verification, key ID + identity tuple check against `SessionContext`, строгие 64 KiB total / 48 KiB payload bounds, message type validation, monotonic deadline и fail-closed parsing. Добавлены round-trip, tamper, identity mismatch, wrong-session-key, timeout, unknown-type и oversized-frame tests. Codec transport-agnostic и пока не подключён к Supervisor/Runtime IPC.
- **Добавлен bounded stream framing:** `read_control_stream_frame` / `write_control_stream_frame` реализуют 4-byte big-endian length prefix с проверкой 64 KiB max, EOF/truncation, empty и oversized frames; покрыто unit tests. Это framing primitive для будущих UDS/Named Pipe adapters.
- **Добавлен отдельный in-process Runtime owner service:** `station_control_service.rs` экспортирует bounded 128-entry mailbox и выделенный single-writer thread для `StationRuntime`; `StationRuntimeControlClient.submit` принимает только bounded AVCS frame и возвращает signed correlated reply. Queue full fail-fast; response timeout допускает точный idempotent retry. Service не запускает Worker и не принимает telemetry/command data.
- **Частично интегрирован Supervisor → Station Runtime control dispatch:** `station_runtime.rs` принимает authenticated `AVCS` frames, проверяет registered session key, exact trusted `SessionContext`, Station/Generation, Artifact capability digest, deadline и strict contiguous per-session sequence. Dispatcher применяет `PREPARE_BINDING`, `WORKER_READY`, `ACTIVATE_BINDING`, `RENEW_BINDING`, `REVOKE_BINDING`, `BINDING_REVOKED` к Runtime-owned `ControlBindingRegistry`; physical command/telemetry payload не передаётся по этому каналу.
- **Replay/idempotency hardening:** `ControlMessageReplayGuard` отделяет classify от commit, обнаруживает exact duplicate, конфликтующий reuse `message_id`, stale sequence и gaps. После успешного process reap хранится bounded terminal tombstone: только точная повторная `BINDING_REVOKED` подтверждается как duplicate; остальные сообщения старой сессии отвергаются. Tombstone key удаляется при bounded FIFO eviction.
- **Acceptance tests added:** полный lifecycle Prepare → READY → ACTIVE → lease renewal → REVOKE → REAP, exact duplicate, wrong capability digest без binding side effect, trusted-context mismatch, sequence gap без consumption и retry финального revoke receipt.
- **Добавлены Runtime acknowledgements:** `apply_supervisor_control_frame_with_reply` применяет входной lifecycle frame и выпускает коррелированный HMAC-защищённый response (`BINDING_PREPARED`, `WORKER_READY_ACCEPTED`, `BINDING_ACTIVE`, `LEASE_RENEWED`, `BINDING_REVOKING`, `BINDING_REVOKED`) с независимой outbound sequence. Для финального REAP receipt используется bounded tombstone: он позволяет повторно выдать только точный финальный ACK после завершения процесса; прочие старые сообщения блокируются. Это in-process API до подключения отдельного OS transport.
- **Worker Ingress fail-closed hardening:** `WorkerIngressHub` теперь имеет отдельный `enqueue_bound_batch(session_id, epoch, ...)`; `publish_next` вызывает только `publish_point_from_binding` и повторно проверяет ACTIVE binding/lease по monotonic clock. Legacy `enqueue_batch` без binding может только буферизовать/диагностировать и при публикации получает `SessionNotAdmitted`; legacy `PointIngress` также не публикует без binding, а unchecked `StationRuntime::publish_point` закрыт от других модулей. **Текущая граница:** Linux UDS и Windows Named Pipe adapters пока вызывают legacy unbound enqueue, поэтому их telemetry fail-closed и не попадает в Point Runtime. Это устранение обхода, не завершённая Data Plane integration.
- **Не реализовано/не подтверждено:** подключение `session_handshake.rs` и `control_protocol.rs` к production Supervisor ↔ Runtime Named Pipes/UDS; OS-protected SecretStore/credential delivery; persistent Epoch/replay/idempotency storage; make-before-break key rotation/revoke across processes; authenticated MAC в каждом Worker Data Plane frame; end-to-end command frame/dispatch/ACK contract.
- **Реализовано как изолированный policy primitive, но не интегрировано:** `startup_grace.rs` предоставляет per-dependency readiness, Generation fencing, monotonic startup/freshness deadlines, GOOD-only readiness, optional dependency degradation, dependency-scoped command admission без deferred queue и suppression только явно разрешённых transient startup diagnostics. Включены unit tests на timeout, stale/uncertain/bad, optional dependency, critical alarm, old Generation и monotonic timestamp checks.
- **Частично интегрировано в Station Runtime foundation:** `station_runtime.rs` хранит Generation-scoped `StartupGraceCoordinator`, принимает policy до старта Runtime, обновляет readiness только от telemetry, принятой через ACTIVE control binding, и повторно проверяет freshness по monotonic clock при `command_dependency_admission`. При смене Generation политика readiness сбрасывается и должна быть загружена заново. Добавлены unit tests на ACTIVE binding → GOOD readiness, UNCERTAIN blocking, freshness expiry и отсутствие переноса policy между Generation.
- **Не реализовано/не подтверждено:** проверка подписи и загрузка Dependency Readiness Graph из реального Artifact manifest; единый readiness snapshot/revision, интеграция с production FBD Scheduler и Alarm Engine, audit journal и фактический Command Engine dispatch/inhibit. `command_dependency_admission` пока является Runtime API gate, а не завершённым Command Engine.
- **Не реализовано/не подтверждено:** actual OS transport integration в отдельный Supervisor ↔ Station Runtime Windows Named Pipes/Linux UDS endpoint, peer ACL/credential checks и Runtime Host startup wiring; persistent Epoch/replay/idempotency store; typed payload decoders for full CONTROL_SNAPSHOT/RESYNC; SecretStore/OS-protected credential handoff; key rotation/revoke orchestration across processes. Текущий `StationRuntimeControlService` — in-process owner queue, не доказывает действующий inter-process control channel и не подключён к production Host transports.
- **Не считать доказательством:** unit tests state machine или isolated `session_auth` primitives не доказывают secure key lifecycle, межпроцессный authenticated session protocol, Generation warm-up или production command path.

До закрытия этих пунктов статус остаётся `PARTIAL / NOT PRODUCTION READY`. Нельзя выдавать Worker `ACTIVE` для production control/command use только на основании PID/SID/UID проверки и Generation match. Telemetry-only локальный endpoint остаётся ограниченным текущим контрактом и его явно заявленными гарантиями.

## 25. MQTT C Worker — Edge-to-Cloud, security and Store-and-Forward

MQTT — отдельный C Worker под единственным lifecycle owner Rust Supervisor. Он инициирует исходящее соединение к брокеру, поэтому удалённый объект за NAT/firewall/mobile uplink не требует входящего port-forward. MQTT broker — транспортный посредник, не замена Station Runtime/WAL.

**Production security:** TLS 1.2+ с полной CA-chain и hostname verification; mTLS — целевой профиль для AVIC Controller. Секреты/сертификаты поступают из SecretStore через защищённый handoff; raw secret запрещён в JSON IPC, argv, environment, logs и artifacts. Anonymous TCP — только локальный тест.

**Paho threading:** callbacks только валидируют границы, копируют payload/topic/properties в bounded ring queue и освобождают память Paho. Они не пишут IPC и не вызывают Station Runtime. Отдельный writer thread передаёт данные с count+byte limits, backpressure и наблюдаемым overflow policy. Offline/in-flight buffer ограничен по count, bytes и TTL; OOM не является допустимым механизмом контроля.

**QoS и durability:** QoS 0/1/2 — broker protocol delivery semantics, не гарантия end-to-end exactly-once. QoS 1 допускает duplicate; QoS 2 не устраняет duplicate после преобразования/повторной обработки на стороне AVIC. Нужны message identity, deduplication и idempotency. Broker PUBACK/PUBCOMP не равны WAL durable receipt и не равны физическому readback.

Store-and-Forward истории выполняет локальный Station Runtime WAL/durable spool. Для входящих QoS 1/2 требуется доказать, что broker acknowledgement следует только после durable receipt или есть эквивалентная replay/dedup recovery схема. Пока этот путь не реализован, приём остаётся VOLATILE_ACCEPTED и не заявляется как без потерь. QoS 0 не имеет гарантии брокерной повторной доставки.

Persistent session/client identity/session expiry/subscription restore, retained messages и LWT должны быть явно настроены. Birth/Death lifecycle messages — не сертификаты и не замена Worker generation/session fencing. Point quality GOOD появляется только после свежего валидного sample; потеря соединения переводит связанные точки в STALE/COMMUNICATION_FAILURE согласно timeout policy.

Sparkplug B — отдельный этап поверх MQTT (Tahu/protobuf): NBIRTH/NDEATH, DBIRTH/DDEATH, typed metrics, aliases, timestamps и payload schema. Не заявлять Sparkplug совместимость до conformance vectors и broker/edge acceptance.

MQTT publish/control запрещён в обход Rust Station Runtime Command Engine. PUBACK/PUBCOMP не подтверждают физическое исполнение; команды требуют LEASE→ARB→VALID, fencing, idempotency, timeout outcome и независимого readback.

### MQTT acceptance gates

- TLS chain/hostname/mTLS/secret rotation и invalid certificate tests на Windows/Linux.
- QoS 0/1/2 duplicate, reconnect, persistent session, session expiry, retained/LWT and broker restart matrix.
- callback thread isolation, bounded queue count+bytes, saturation/flood, bounded shutdown and resource ceiling.
- local WAL durability, crash/power-loss/disk-full/replay ordering/dedup; prove ack-after-durable or explicitly retain VOLATILE_ACCEPTED.
- Rust Supervisor lifecycle + authenticated Worker IPC + direct Worker→Station Runtime Data Plane; no Python adapter/launcher hot path.
- MQTT 3.1.1/5.0 broker interoperability; Sparkplug B is separate gated capability.
- SET/publish disabled until Command Engine acceptance.

**Текущий кодовый статус:** DEV267 Paho C Worker — read-only MQTT 3.1.1 anonymous TCP prototype; TLS, SecretStore, MQTT 5, Sparkplug B, durable Store-and-Forward, Rust Supervisor lifecycle and direct Station Runtime Data Plane are not implemented. It is not production-ready.

MQTT также реализуется как отдельный C Worker; существующий Paho C prototype остаётся read-only и не считается production-ready до общей Supervisor/Station Runtime integration.
