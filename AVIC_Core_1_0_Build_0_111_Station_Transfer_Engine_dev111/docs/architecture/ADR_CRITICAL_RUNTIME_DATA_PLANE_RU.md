# AVIC Core — нормативная архитектура критического Runtime и Data Plane

Дата утверждения: 30.11.2026  
Статус: **обязательное архитектурное решение (ADR, normative)**  
Область: AVIC Core 1.0, Rust Supervisor, Rust Station Runtime, C/Python Workers, Worker Data Plane, Command Engine, deployment и HA.

Этот документ фиксирует утверждённую 30 ноября архитектуру. Он имеет приоритет над более ранними DEV-описаниями, диаграммами и реализациями, если они противоречат ему. Старые документы сохраняются как исторические свидетельства, но противоречащие целевые решения считаются superseded/legacy и не могут использоваться как основание для нового production пути.

## 1. Неподвижные принципы

1. **Единый владелец каждого ресурса и состояния.** Никакого второго process owner, Point/Signal owner, command owner или telemetry journal owner.
2. **Control Plane отдельно от Data Plane.** Supervisor управляет процессами и их жизненным циклом; он не становится транзитным узлом высокочастотной телеметрии.
3. **Fail-closed.** Неизвестная идентичность, версия, Generation, lease, authority, quality, состояние interlock или результат операции не трактуются как безопасные defaults.
4. **No silent fallback.** Ошибка C Worker, Rust Runtime, WAL или IPC не переключает production на старый Python driver, in-memory persistence или обходной канал.
5. **Одинаковая модель для Windows и Linux.** Windows — обязательная целевая платформа, Linux — обязательная платформа для будущих AVIC/JACE-подобных контроллеров. Успех одной ОС не доказывает готовность другой.
6. **Скорость не достигается обходом безопасности.** Все очереди, буферы, deadlines, retries, locks и состояния имеют явные пределы и наблюдаемость.

## 2. Целевая архитектура и владение

Целевой путь инженерии и исполнения:

`Python AVIC Core → Project Store / Compiler → Station Artifacts → Deployment Manager → Rust Supervisor + Rust Station Runtime`

### 2.1 Python AVIC Core — Engineering / Configuration Plane

Владеет:
- инженерными проектами, объектной моделью и конфигурацией Project / Station / Network / Driver Instance / Point;
- редакторами, FBD-моделями и компиляцией проекта в версионированные Station Artifacts;
- Driver Manager, реестром/подписями пакетов, лицензией, RBAC, пользовательскими полномочиями и аудитом;
- Deployment Manager: подготовкой, проверкой совместимости, staging и запросом активации;
- инженерными операциями и наблюдаемостью через публичные Runtime API.

Core не является владельцем OS process handles C/Python Workers, не запускает и не завершает Worker напрямую через Popen/CreateProcess и не является production WAL writer. После завершения миграции управление процессами выполняется через Rust Supervisor API.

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

Supervisor остаётся единственным владельцем lifecycle каждого Worker. Никакой Python Core service, adapter или watchdog не может параллельно запускать/останавливать тот же процесс.

### 2.3 Rust Station Runtime — Execution / Data Plane

Rust Station Runtime — авторитетный владелец исполнения станции:
- canonical Point/Signal Runtime: значения, quality, timestamps, source identity, sequence и Generation;
- admission и изолированные per-Worker telemetry lanes с общим Station ceiling и bounded fairness;
- FBD Scheduler и исполнение скомпилированных Station Artifacts;
- ingress WAL и восстановление telemetry state;
- Command Gateway / Command Engine, ownership/lease, arbitration, validation и command receipts;
- согласование Generation, Artifact ID, Worker session и Point Sequence;
- локальная автономность станции при недоступности Engineering/Core plane в пределах явно разрешённой политики.

Station Runtime не запускает и не завершает OS процессы Worker самостоятельно. Для этого он использует Rust Supervisor control plane. Он не должен передавать telemetry payload через Supervisor: C/Python Worker Data Plane подключается непосредственно к Station Runtime по аутентифицированному локальному транспорту.

Station Runtime — единственный авторитетный владелец текущих значений точек и telemetry WAL. Транспортные очереди/кэши не являются вторым PointStore.

### 2.4 C protocol Workers

C Worker владеет только конкретным протокольным обменом, сетевыми/serial соединениями, преобразованием протокольных сообщений и ограниченными локальными буферами/диагностикой. Rust Supervisor единолично управляет OS lifecycle этих C Workers. C Worker не владеет Point Runtime, RBAC, лицензированием, командной арбитрацией, WAL или Station Artifact activation.

### 2.5 KNX — отдельное Python-исключение

KNX остаётся Python/xknx driver под управлением Python AVIC Core DriverManager. Его lifecycle остаётся в Python DriverManager и не передаётся Rust Supervisor; он не включается в C Worker Host, C Worker SDK или C Worker restart/fencing domain. Это отдельный согласованный путь, а не Python fallback для других протоколов. При переходе Point Runtime в Rust Station Runtime KNX должен публиковать telemetry через утверждённый bidirectional DriverManager/Station Runtime IPC ingress contract. Прямое изменение Python Core Point Runtime — текущая legacy/foundation интеграция, а не конечная точка целевой архитектуры.

## 3. Обязательная языковая политика драйверов

**Все протокольные драйверы реализуются на C, единственное исключение — KNX на Python под управлением Python AVIC Core DriverManager.**

- BACnet/IP и будущий BACnet MS/TP — C Worker.
- Modbus TCP и Modbus RTU — C Worker.
- MQTT — C Worker (Eclipse Paho C).
- SNMP — будущий C Worker.
- OPC UA Client/Server — C Worker.
- Siemens S7 — C Worker.
- Любые новые протокольные драйверы — C Worker, если отдельным решением не изменена политика.
- **KNX — единственное исключение:** Python/xknx driver, управляемый Python AVIC Core DriverManager; он не является C Worker и не управляется Rust Supervisor.

Запрещено:
- Python fallback для BACnet, Modbus, MQTT, OPC UA, S7, SNMP и других C-драйверов;
- Rust как реализация полевого протокольного движка;
- загрузка native protocol libraries внутрь Python Core;
- автоматическое переключение на legacy adapter при отказе нового Worker.

KNX Python driver остаётся отдельным путём под Python DriverManager; его lifecycle не смешивается с C Worker lifecycle Rust Supervisor. KNX не включается в C SDK и не подключается к C Worker endpoint. Для передачи данных в Station Runtime используется утверждённый bidirectional DriverManager/Station Runtime IPC ingress contract; он обязан иметь bounded delivery, scope, Generation/sequence, quality mapping и fault diagnostics. Текущая in-process интеграция с Python Core Point Runtime не является конечной архитектурой после переноса Point Runtime в Rust.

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
- C SDK применяется только к C Workers. KNX использует Python DriverManager interface и утверждённый IPC ingress contract; он не использует C SDK и не входит в C Worker process lifecycle.

### 4.3 Обязательная проверка каждого драйвера

Ни один C Worker или KNX Python driver не допускается в production только на основании общего теста библиотеки. Для каждого протокола и каждого профиля отдельно обязательны:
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
- Python Core может author/compile/inspect FBD, но не является production execution engine для deployed controller logic.
- FBD Scheduler не находится в Rust Supervisor и не запускается как независимый конкурирующий scheduler в Python после migration.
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
- C Workers и KNX Python DriverManager не имеют filesystem доступа к WAL и не назначают commit index.
- Python Core не является production persistence fallback.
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
- Нельзя удалять legacy до прохождения acceptance нового C/Python Worker и доказанного rollback plan; нельзя одновременно разрешать старый и новый process owner.
- KNX Python DriverManager path — не legacy: это единственное утверждённое исключение; его lifecycle не передаётся Rust Supervisor.
- Старые архитектурные документы с Python Core Point Runtime, общим Supervisor telemetry broker или Rust protocol drivers считаются superseded там, где противоречат этому ADR.

## 11. Обязательная проверка изменений

Каждый PR, изменение кода, протокола, схемы, workflow, deployment или документации обязан:
- назвать затронутые разделы этого ADR;
- проверить ownership: Core / Supervisor / Station Runtime / Worker;
- проверить Control Plane vs Data Plane и запрет Supervisor telemetry proxy;
- проверить C-only driver policy и единственное KNX Python exception;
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
- Реализовать и проверить C Workers для протоколов; KNX Python остаётся единственным исключением.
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
- Текущий `knx_adapter.py` создаётся Python DriverManager и напрямую получает `core.point_runtime`; это прежняя in-process интеграция. При активации Rust Station Runtime она должна быть заменена на утверждённый DriverManager → Station Runtime IPC ingress без передачи KNX lifecycle Rust Supervisor.
- До доказательства указанной границы никакой telemetry hot path, Point Runtime или WAL не включается в production через Supervisor Host process. Временный foundation-код не создаёт права на изменение целевой архитектуры.

Следующее архитектурное изменение, которое переносит Station Runtime из foundation в исполняемую подсистему, обязано определить process boundary, authenticated control binding contract с Supervisor, прямое Worker ↔ Station Runtime transport, Windows/Linux service lifecycle и failover/restart semantics до подключения production Workers.


## 14. KNX Python Worker — асинхронная изоляция от FBD

KNX/xknx остаётся единственным Python protocol driver и сохраняет свой утверждённый lifecycle под Python AVIC Core DriverManager. Это исключение по языку и владельцу процесса, но не исключение из admission, isolation, observability и failure-containment требований.

Обязательная целевая схема:
- KNX DriverManager adapter публикует значения в Rust Station Runtime через отдельный асинхронный IPC ingress; прямой доступ KNX adapter к production `core.point_runtime` после миграции запрещён.
- Передача выполняется через bounded per-KNX queue с лимитами item/bytes/rate, deadline, backpressure и явной политикой overflow.
- KNX receive loop не ждёт обработки Point Runtime/FBD и не выполняет синхронные вызовы в контуре FBD.
- Python GIL, GC pause, зависание xknx, reconnect или flood KNX не блокируют Station Runtime, FBD Scheduler или другие Worker lanes.
- Переполнение/потеря данных отражаются через diagnostics и Point Quality/staleness; нельзя молча отбрасывать samples и оставлять GOOD quality.
- Sequence, Station/Driver Instance scope, Generation, source identity, timestamps и quality mapping проверяются Station Runtime так же строго, как для C Workers.
- Supervisor не становится владельцем KNX lifecycle; DriverManager остаётся единственным process owner KNX. Не допускается второй watchdog/launcher того же процесса.

Acceptance: flood/slow consumer, GC/pause injection, xknx disconnect/reconnect, malformed telegram, queue saturation, deadline expiry, stale Generation, process crash/restart и независимая работа FBD должны быть покрыты тестами. KNX не считается production-ready для Rust Station Runtime до end-to-end acceptance этого IPC пути на Windows и Linux.

## 15. Fencing — process identity недостаточно

PID сам по себе не является fencing token: PID может переиспользоваться, а старый Worker может иметь уже подготовленный или отправленный сетевой пакет. Для каждого Worker session и каждого сообщения Data Plane обязательны:
- trusted Worker ID и Driver Instance scope;
- Station ID;
- process identity, привязанная к OS process handle/child identity, а не только к строковому PID;
- активные Artifact ID и Generation;
- монотонный Station/Worker Epoch (fencing token), не переиспользуемый после restart/takeover;
- sequence и session identity.

Station Runtime принимает telemetry только если все identity/scope/generation/epoch соответствуют актуальному trusted binding. При stop/restart/quarantine/takeover старые sessions и endpoints отзываются до admission новой session; stale frame всегда отклоняется. Supervisor сначала отзывает Worker authority и завершает process tree (graceful stop → bounded wait → terminate/kill → reap), затем сообщает новый binding. Новый Worker не получает authority до подтверждения снятия старого владельца или внешнего fencing.

Для команд действуют дополнительные ограничения:
- Worker не может самостоятельно создавать/повторять физические команды; каждый write доставляется только по Command Engine receipt с конкретным owner/lease/epoch/generation/deadline.
- После потери lease/epoch Worker обязан прекратить выдачу новых writes и закрыть/сбросить принадлежащие ему transport sessions при остановке.
- Повтор команды с неопределённым исходом запрещён, пока Command Engine не выполнит reconciliation/readback и не установит безопасную повторяемость.
- Протоколы/устройства, поддерживающие remote fencing token или transaction sequence, должны использовать его; поддержка фиксируется в capability manifest.

**Физическое ограничение:** BACnet/Modbus и другие устройства могут не поддерживать удалённый epoch/fencing token. AVIC не может отозвать пакет, который уже покинул хост/NIC и находится в сети или принят устройством. Для таких устройств acceptance обязана включать bounded process termination, transport close, single-owner lease, command expiry до отправки (если поддерживается), независимый physical readback и состояние OUTCOME_UNKNOWN при неопределённом результате. Нельзя заявлять абсолютную защиту от уже отправленного пакета без поддержки со стороны устройства/протокола.

## 16. IPC hot path — бинарный, bounded, измеряемый

Worker ↔ Station Runtime Data Plane не использует JSON, текстовые сериализаторы или неограниченные очереди на горячем пути. Wire format должен быть бинарным, версионированным, с явным endian, фиксированными размерами header, проверяемыми длинами, reserved-zero правилами и bounded payload.

Транспортная стратегия:
- Shared Memory / bounded ring buffer допустимы для процессов на одном host, если ownership, атомарность публикации, memory ordering, crash recovery, backpressure и ACL доказаны.
- Linux UDS и Windows Named Pipes остаются поддерживаемыми локальными transport adapters; transport API и wire contract едины.
- Zero-copy/FlatBuffers/fixed-layout оптимизация выбирается только после benchmark на целевых Windows/Linux хостах; формат не должен зависеть от ABI/packing компилятора C.
- Каждый Worker имеет отдельную lane, fairness budget и лимит памяти; общий Station ceiling обязателен.
- Медленный Worker не блокирует соседние lanes или FBD Scheduler. На saturation применяются bounded backpressure/deadline и корректное ухудшение Quality, а не скрытая потеря данных.
- Supervisor Control Plane передаёт только control-plane binding/health, никогда telemetry payload.

Acceptance: throughput/latency p50/p95/p99, CPU per point/sec, memory bound, flood isolation, slow reader, process crash mid-frame, malformed/oversized frame, sequence gap/duplicate, Windows/Linux parity и soak. Нельзя объявлять zero-copy или deterministic latency без измерений на целевом железе.

## 17. FBD state migration между Artifact Generation

Artifact manifest обязан содержать:
- стабильный Block ID (не позиционный индекс/имя на странице);
- block type, implementation/runtime version и state schema version;
- явную state migration policy: `PRESERVE_COMPATIBLE`, `MIGRATE` с указанной версией преобразования или `RESET_DECLARED`;
- описание зависимостей и execution ordering, нужных для безопасной активации.

При `stage` новый Artifact проверяется без изменения активного состояния. Перед `activate` Runtime формирует согласованный snapshot старого FBD state на commit barrier. Состояние переносится только при совпадении стабильного Block ID и совместимых type/schema либо через зарегистрированный детерминированный мигратор. Неизвестная/неподдерживаемая схема не интерпретируется эвристически.

Правила по умолчанию:
- Timer, counter, integrator, latch, PID и edge/trigger blocks не должны молча обнуляться или переноситься по совпадению имени.
- `RESET_DECLARED` разрешён только если инженер явно выбрал reset и политика блока допускает его; событие reset записывается в deployment/audit log.
- Если блок требует preserve/migrate, но мигратор отсутствует/ошибся, activate отклоняется, активная Generation остаётся неизменной.
- Переключение выполняется атомарно для Artifact ID + Generation + FBD state snapshot. Нельзя смешивать старые блоки с новой Generation.
- Rollback использует snapshot, совместимый с возвращаемым Artifact; физические команды и side effects не откатываются повторным исполнением.

Acceptance включает hot stage/activate, rollback, несовпадение block ID/type/schema, мигратор error, timer deadline/monotonic clock, integrator continuity, latch/edge semantics, power loss во время stage/activate и Windows/Linux parity.
