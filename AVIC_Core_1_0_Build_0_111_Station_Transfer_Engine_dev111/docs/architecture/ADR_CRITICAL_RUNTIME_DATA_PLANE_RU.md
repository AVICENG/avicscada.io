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

KNX остаётся Python/xknx protocol implementation, но исполняется в отдельном изолированном Python Adapter Host/runner profile с выделенным/pinned venv и явным набором зависимостей. Rust Supervisor владеет его process lifecycle, watchdog, resource limits, graceful shutdown, restart и recovery, однако KNX не смешивается с Native C Worker Host, C SDK или C Worker restart/fencing policy. Python DriverManager отвечает только за catalog/configuration/inventory и не запускает, не перезапускает и не владеет production driver processes. Python Adapter Host передаёт telemetry напрямую в Rust Station Runtime по asynchronous binary bounded authenticated Data Plane contract; Supervisor не проксирует payload. GIL/GC pause, asyncio stall, reconnect/flood или зависание KNX не должны блокировать FBD Scheduler либо соседние C Worker lanes. In-process KNX adapter внутри Python Core — transitional legacy path, не целевая production архитектура.

## 3. Обязательная языковая политика драйверов

**Все протокольные драйверы реализуются на C, единственное исключение — KNX на Python/xknx в отдельном Python Adapter Host под lifecycle Rust Supervisor. Python AVIC Core DriverManager отвечает только за catalog/configuration/inventory.**

- BACnet/IP и будущий BACnet MS/TP — C Worker.
- Modbus TCP и Modbus RTU — C Worker.
- MQTT — C Worker (Eclipse Paho C).
- SNMP — будущий C Worker.
- OPC UA Client/Server — C Worker.
- Siemens S7 — C Worker.
- Любые новые протокольные драйверы — C Worker, если отдельным решением не изменена политика.
- **KNX — единственное исключение:** Python/xknx implementation в отдельном Python Adapter Host profile; lifecycle управляется Rust Supervisor отдельно от Native C Worker Host.

Запрещено:
- Python fallback для BACnet, Modbus, MQTT, OPC UA, S7, SNMP и других C-драйверов;
- Rust как реализация полевого протокольного движка;
- загрузка native protocol libraries внутрь Python Core;
- автоматическое переключение на legacy adapter при отказе нового Worker.

KNX Python Adapter Host остаётся отдельным runner profile под lifecycle control Rust Supervisor; его lifecycle policy отделена от Native C Worker Host. KNX не включается в C SDK и не использует C Worker process profile. Для передачи данных в Station Runtime Python Adapter Host использует прямой binary bounded authenticated Data Plane ingress; Supervisor не принимает и не пересылает telemetry payload. Python DriverManager остаётся catalog/configuration/inventory facade, без process ownership. Текущая in-process интеграция с Python Core Point Runtime является transitional legacy path.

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
- C SDK применяется только к C Workers. KNX Python Adapter Host реализует совместимый binary Data Plane transport отдельно от C SDK и имеет отдельный Supervisor runner profile; Python DriverManager не владеет его process lifecycle.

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
- C Workers и KNX Python Adapter Host не имеют filesystem доступа к WAL и не назначают commit index.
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
- Fencing проверяет process identity вместе с Worker ID, Station/Driver scope, Artifact ID, Generation и активным epoch/session/sequence; PID сам по себе не доказывает идентичность процесса или право публикации.
- Station Runtime отвергает stale Generation/epoch/session и sequence regression; Supervisor подтверждает остановку старого process tree до разрешения нового C/Python Adapter Host generation.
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
- KNX Python Adapter Host path — не legacy: это единственное утверждённое исключение; Rust Supervisor управляет его отдельным runner profile. Старый in-process KNX adapter в Python Core является transitional legacy.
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
- Текущий `knx_adapter.py` создаётся in-process внутри Python DriverManager и напрямую получает `core.point_runtime`; это transitional legacy и не соответствует production target. Production target — отдельный Python/xknx Adapter Host/runner profile с lifecycle под Rust Supervisor, отдельно от Native C Worker Host, и прямым binary bounded Data Plane ingress в Station Runtime. Python DriverManager остаётся только catalog/configuration/inventory facade.
- До доказательства указанной границы никакой telemetry hot path, Point Runtime или WAL не включается в production через Supervisor Host process. Временный foundation-код не создаёт права на изменение целевой архитектуры.

Следующее архитектурное изменение, которое переносит Station Runtime из foundation в исполняемую подсистему, обязано определить process boundary, authenticated control binding contract с Supervisor, прямое Worker ↔ Station Runtime transport, Windows/Linux service lifecycle и failover/restart semantics до подключения production Workers.


## 14. KNX Python Adapter Host — isolated exception

KNX remains the only Python protocol implementation. Its production process is a separate Python/xknx Adapter Host runner profile; **Rust Supervisor owns its OS process lifecycle**, watchdog, resource limits, graceful stop, restart, recovery and fencing. Python AVIC Core DriverManager is only catalog/configuration/inventory facade: it must not launch, restart or own production KNX processes. KNX is not part of Native C Worker Host or C SDK and does not inherit C Worker restart policy.

Production data path:
`KNX Python Adapter Host ↔ authenticated asynchronous binary bounded IPC ↔ Rust Station Runtime`.

Mandatory properties:
- Receive loop never waits for Point Runtime/FBD processing and has no synchronous callback into Python Core Point Runtime.
- Per-KNX lane has item/byte/rate bounds, deadlines, backpressure, overflow policy and health counters; Station-wide ceiling and fairness apply.
- GIL/GC pause, asyncio stall, xknx reconnect/flood or process crash cannot block FBD Scheduler or neighboring C Worker lanes.
- Station Runtime validates trusted Worker/Adapter ID, Station/Driver Instance scope, Artifact ID, Generation, Epoch, session, sequence, timestamp and quality.
- Queue overflow, dropped samples, stale data or reconnect gaps are visible in diagnostics and reflected in Point Quality/freshness; no silent loss with GOOD quality.
- Current in-process `knx_adapter.py` direct access to `core.point_runtime` is transitional LEGACY / NON-EXECUTING for production. It may remain only during controlled migration, not as a silent fallback.

Acceptance: KNX flood/slow consumer, GC/asyncio stall injection, xknx disconnect/reconnect, malformed telegram, queue saturation, deadline expiry, stale Generation/Epoch, process crash/restart and independent FBD execution; Windows and Linux service lifecycle and transport parity. Until these pass, KNX Adapter Host is not production-ready.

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

The high-frequency C Worker / KNX Adapter Host ↔ Rust Station Runtime hot path is binary, versioned, authenticated, bounded and ABI-independent. JSON/text serialization and unbounded queues are prohibited on this path. Wire format defines explicit endian, fixed header, schema/version, strict lengths, reserved-zero checks, bounded payload, identity/generation/epoch/session/sequence and quality/timestamp semantics.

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
