# AVIC System Supervisor — аудит соответствия кода архитектуре V1 (DEV314)

Дата: 29.11.2026  
Ветка: `runtime/rust-supervisor-dev295`  
Статус: статический source audit. Это не runtime acceptance и не результат выполнения тестов.

## 1. Вывод

Текущий Rust crate — полезный process/IPC prototype, но пока не является системной службой Supervisor и не может безопасно заменить действующий Python process owner. Архитектурный контракт V1 намеренно шире текущего кода. Следующие этапы должны закрывать конкретные P0/P1 разрывы, а не добавлять несвязанные функции.

## 2. Критические разрывы (P0)

### P0.1 Нет работающего inbound IPC consumer/proxy

В `lib.rs` `spawn_child_io()` запускает stdout reader и передаёт кадры в bounded `sync_channel(128)`. Receiver хранится в `ManagedWorker.inbound`, но в публичном API нет операции, которая читает и маршрутизирует эти кадры в Core. При заполнении канала stdout reader блокируется на `sender.send()`; затем может заполниться OS stdout pipe и заблокировать Worker. Наличие reader thread само по себе не доказывает непрерывное дренирование.

**Требование:** до подключения реальных Worker создать один определённый inbound consumer с bounded routing, correlation, event delivery и политикой переполнения. Lifecycle/control traffic не должен зависеть от медленного потребителя telemetry.

### P0.2 Нет containment дерева процессов

Текущий код использует `Command::new(...).spawn()` и `Child::kill()`. В нём нет Windows Job Objects, Linux process group/session или cgroup. Завершение прямого PID не гарантирует завершение потомков Worker.

**Требование:** реализовать OS-specific containment до production launch; тестировать Worker, который создаёт grandchild, и подтверждать отсутствие потомков после stop/crash.

### P0.3 Stop не соответствует нормативной bounded shutdown модели

Текущий `ManagedWorker::stop()` немедленно вызывает `child.kill()`, затем `child.wait()`; отсутствуют QUIESCE/DRAIN/CANCEL/SHUTDOWN, grace period и общий deadline. Это kill прямого child, не ступенчатая остановка дерева. Отсутствует проверка закрытия stdout/stderr reader threads.

**Требование:** stop orchestration с конечными deadlines, process-tree termination, reap и подтверждённым закрытием всех IPC задач. STOPPED допустим только после доказанного завершения containment group и освобождения ресурсов.

### P0.4 Нет реального READY handshake

После spawn состояние выставляется STARTING. Это правильно лучше ложного READY, но Worker не проходит challenge/response, identity, scope, generation и capability verification. Входящие кадры не интерпретируются как handshake.

**Требование:** отдельный handshake protocol, challenge по выделенному inherited IPC channel и READY только после проверки всех полей и готовности reader/writer.

## 3. Высокие приоритеты (P1)

### P1.1 Generation не переживает restart Supervisor

`ManagedWorker.generation` начинается с `WorkerGeneration::INITIAL` для каждого нового объекта. Он увеличивается только в памяти при `restart()`. Durable counter и supervisor_epoch отсутствуют.

**Риск:** после перезапуска службы generation может повториться.  
**Требование:** durable atomic reservation generation + уникальный supervisor_epoch; recovery обязана fence/cleanup предыдущей сессии до новых spawn.

### P1.2 Состояние STARTING назначается после фактического spawn

`ManagedWorker::spawn()` сначала вызывает `spawn_child_io()`, то есть создаёт процесс, и только затем инициализирует lifecycle как REGISTERED и переводит его в STARTING.

**Риск:** реальная последовательность событий не соответствует state machine; ошибки spawn не отражаются единообразным lifecycle event.  
**Требование:** REGISTERED → STARTING фиксируется до OS spawn; spawn success/failure и handshake отражаются как события и переходы.

### P1.3 Backoff блокирует вызывающий поток

`restart()` вызывает `thread::sleep(delay)`. Restart не является независимой фоновой задачей/планировщиком; управляющий поток может блокироваться на backoff.

**Требование:** monotonic scheduler/timer queue; stop/health/control requests должны оставаться отзывчивыми во время ожидания restart.

### P1.4 Нет verified launch descriptor / executable digest

`WorkerSpec` содержит id, path, args и RestartPolicy. `validate_spec()` проверяет только непустой ID, абсолютный существующий файл и restart bounds. Нет package digest, executable digest, trusted root, allowlisted environment, scope, capabilities, resource limits или защиты от подмены файла.

**Требование:** заменить WorkerSpec на валидируемый immutable launch descriptor; digest и доверенный staging должны проверяться до spawn, а доступ к active package должен быть защищён от записи.

### P1.5 IPC frame parser не валидирует AVIC envelope

`read_ipc_frame()` проверяет длину и UTF-8, но не JSON schema, contract/version, worker scope, message type, sequence, correlation, supervisor_epoch или generation.

**Требование:** отдельный versioned envelope validator перед маршрутизацией. Сохранить прозрачность protocol payload: Supervisor валидирует транспортный контракт, но не декодирует BACnet/Modbus payload.

### P1.6 Нет watchdog/progress model

Текущий status в основном вызывает `Child::try_wait()` и сообщает Running/Exited. Heartbeat, sequence advancement, request deadlines, queue saturation watchdog и host resource health не реализованы.

**Требование:** разделить process liveness, IPC health, Worker progress, request health, host resource health и Core connectivity.

### P1.7 Управление IPC threads неполное

Writer JoinHandle сохраняется; stdout reader и stderr drainer JoinHandle не сохраняются. Inbound channel может блокировать reader; stderr tail не имеет redaction policy и не публикуется через диагностический API.

**Требование:** явное владение всеми задачами, cancellation/close semantics, bounded join deadlines и тесты на отсутствие orphan threads.

### P1.8 Restart policy — только MVP

Есть ограничение max_restarts и exponential backoff без jitter. Нет sliding window, circuit breaker policy, stable READY interval для reset, reason classification и ручного override audit.

**Требование:** централизованная restart state machine; transient protocol errors не должны рестартовать процесс.

## 4. Порядок устранения — не менять местами

1. **S1 Process Host:** launch descriptor + containment + deterministic tree stop/reap.
2. **S2 IPC Session:** inbound consumer, strict envelope, handshake, correlation, bounded routing.
3. **S3 Lifecycle/Fencing:** durable epoch/generation, state transitions как единственный mutation path, watchdog и restart scheduler.
4. **S4 Core Control API:** Named Pipe/UDS, ACL, authz, idempotency и события.
5. **S5 Migration:** Python consumer audit, поэтапное переключение Worker, затем запрет прямого Python spawn.

Порядок важен: нельзя подключать production C Worker до S1–S3; нельзя удалять Python launcher до доказанной parity и миграции всех call sites.

## 5. Обязательные тесты для найденных разрывов

- stdout producer быстрее consumer: память ограничена, control plane не блокируется, переполнение приводит к предсказуемому состоянию;
- Worker создаёт grandchild: stop/crash Supervisor не оставляет потомков;
- Worker зависает на shutdown: общий stop deadline соблюдается;
- handshake: wrong challenge, wrong identity, missing capability, wrong scope, wrong epoch/generation;
- restart Supervisor: generation не повторяется, старые процессы и сообщения fencing;
- backoff: во время ожидания обслуживаются status/stop/control;
- launch tampering: замена executable после staging отвергается;
- IPC: malformed JSON, unsupported contract, sequence replay, correlation mismatch;
- threads: многократные start/stop/restart не оставляют writer/reader/drainer threads;
- fault injection на Windows и Linux.

## 6. Что не делать

- Не добавлять Rust реализацию протоколов.
- Не вводить Python/Rust fallback для C Worker.
- Не считать PID или heartbeat эквивалентом READY.
- Не запускать Worker, если containment не гарантирован.
- Не принимать stale generation/epoch.
- Не удалять Python launcher до завершения consumer audit.
- Не ослаблять acceptance ради зелёного CI.
- Не объявлять production readiness на основании unit tests отдельных helper-функций.
