# DEV340 — аудит миграции DriverManager на Rust Supervisor

Дата: 30.11.2026  
Статус: архитектурный этап / обязательные решения перед переносом process ownership.  
Основание: ветка DEV339; это аудит фактического кода, не заявление о завершённой интеграции.

## 1. Результат проверки текущего кода

Проверены:
- `avic_core/drivers/manager.py`
- `avic_core/drivers/native_worker.py`
- `tests/test_rust_driver_manager_dev219.py`
- `rust/avic-system-runtime/Cargo.toml`
- `rust/avic-system-runtime/src/lib.rs`
- `docs/architecture/RUST_SUPERVISOR_INTEGRATION_RU.md`

Подтверждённое состояние:

1. Python `DriverManagerService` создаёт адаптеры BACnet/IP, Modbus TCP/RTU и MQTT и запускает polling/event sessions.
2. C Worker адаптеры создают `NativeWorkerPointAdapter`, который использует Python `NativeDriverWorker`.
3. `NativeDriverWorker` содержит `subprocess.Popen`, reader/stderr threads, очереди, lifecycle, framing и IPC exchange. То есть именно Python сейчас создаёт и завершает C Worker процессы.
4. Rust `WorkerSupervisor` уже имеет process containment, IPC framing/validation, correlation, READY, watchdog, durable epoch и heartbeat API, но crate собран как library-only. В Cargo.toml нет daemon binary, local control endpoint или host service.
5. Python тест DEV219 прямо закрепляет отсутствие регистрации Rust protocol worker в DriverManager. Он не подтверждает ownership migration.
6. Существующий integration design верно описывает целевую цепочку C Worker ↔ Rust Runtime ↔ Python Core, но её локальный endpoint и Python client ещё не реализованы.

**Вывод:** процессное владение не мигрировало. Сегодня нельзя заявлять, что Rust Supervisor управляет реальными C Worker из DriverManager. Одновременный запуск Python NativeDriverWorker и Rust WorkerSupervisor для одной DriverInstance запрещён.

## 2. Главная архитектурная коллизия

Нельзя встроить отдельный `WorkerSupervisor` в каждый Python adapter или запускать его как дочерний процесс Core на каждое подключение:

- Core restart уничтожит/потеряет контроль над дочерним Supervisor и создаст риск orphan/duplicate worker;
- несколько Core/station instances смогут открыть независимые Supervisor;
- durable epoch и lock защитят только экземпляр Supervisor с одним state directory, но не заменяют service ownership и reconnect protocol;
- синхронные Rust API требуют одного сериализованного владельца mutable WorkerSupervisor state;
- Python Point Runtime должен продолжать быть единственным владельцем point values/quality и не должен передавать эти полномочия Rust.

Поэтому Rust Runtime host должен быть отдельным долгоживущим процессом/службой AVIC, запускаемым установщиком/Service Manager, а не дочерним процессом DriverManager. Он сохраняет Worker и их generation при перезапуске Python Core. Core переподключается к host и восстанавливает subscriptions/bindings.

## 3. Целевая модель владения

| Область | Единственный владелец |
|---|---|
| C Worker OS process, stdin/stdout/stderr, process tree | Rust Runtime host |
| Worker READY, heartbeat, deadlines, generation, restart/quarantine | Rust Runtime host |
| DriverInstance, config, RBAC, licensing, audit | Python AVIC Core |
| Point bindings, conversion, point value/quality, Point Runtime | Python AVIC Core |
| Field protocol semantics | соответствующий C Worker |
| KNX/xknx | отдельная Python/XKNX интеграция; не мигрировать в C Worker без решения |

Python Core не получает PID/pipe handles и не запускает/останавливает C executable. Он получает только ограниченный versioned client API.

## 4. Runtime host и локальный endpoint

Необходимы два раздельных IPC слоя:

1. C Worker ↔ Rust Supervisor: существующий `avic.driver.ipc` v1, без изменения его семантики.
2. Python Core ↔ Rust Runtime host: отдельный host-control protocol, версия 1. Он не должен переиспользовать C Worker envelope как управляющий API.

Host-control protocol:
- length-prefixed UTF-8 JSON, максимальный размер ограничен;
- request_id/correlation_id, deadline, API version;
- installation_id, project_id, station_id, driver_instance_id;
- client identity + OS-level access control;
- строгая схема операций и полей, неизвестные поля/операции отклоняются;
- никаких shell-команд, произвольных executable paths от Python или передачи секретов в argv/env/log;
- ограниченные очереди, backpressure, rate limits и per-client quotas.

Транспорт:
- Linux: Unix domain socket с каталогом и socket permissions, service account ownership.
- Windows: named pipe с явным DACL, доступ только AVIC service identity и разрешённому Core identity.
- Не использовать открытый TCP listener, даже только loopback, как основной локальный control plane.
- Endpoint path/name фиксируется на установку; клиент проверяет версию, installation identity и peer identity.
- Host должен поддерживать несколько одновременных Core client connections без передачи владения Worker клиентам.

Операции API:
- `StartWorker`: idempotency key + trusted WorkerSpec; ответ содержит worker_id, generation, lifecycle, READY status.
- `StopWorker`: idempotent, подтверждение только после завершения дерева процесса или явная ошибка/fenced state.
- `WorkerStatus`: process lifecycle, READY, heartbeat, restart count, last failure, generation.
- `SendRequest`: envelope сохраняется и проверяется Rust; bounded request deadline/correlation.
- `ReceiveEvents`: bounded stream/cursor для sample, discovery, fault, diagnostics и command responses.
- `AcknowledgeEvent`: только если event delivery использует durable cursor/ack; семантика доставки фиксируется отдельно.
- `RuntimeDiagnostics`, `ListWorkers`, `StopAll` (StopAll — только привилегированный shutdown/admin operation).

Host должен быть единственным потребителем stdout C Worker и единственным владельцем его stdin. Python не читает pipe напрямую.

## 5. Жизненный цикл и reconnect Core

1. Service Manager запускает Rust Runtime host при загрузке ОС; host получает durable state directory и exclusive lock.
2. Host восстанавливает epoch и не принимает старые поколения/корреляции.
3. Python Core подключается, аутентифицирует локальный endpoint и передаёт installation identity.
4. Core загружает DriverInstance inventory, сверяет desired state с фактическим runtime inventory.
5. Для совпадающих DriverInstance Core reattach-ится к существующему worker/generation; не посылает второй StartWorker.
6. Если конфигурация изменилась — staged stop/reconfigure/start с fencing старой generation. Не replay-ить старые write commands.
7. При остановке Core worker остаётся под Rust host, если политика установки/оператора не требует StopAll. При остановке AVIC service выполняется упорядоченное shutdown.
8. После восстановления Core восстанавливает subscriptions и получает свежие значения; старые события не переводятся в GOOD без нового подтверждения/сверки.

Desired state и observed state должны быть раздельны. Persisted DriverInstance.state=RUNNING не доказывает, что worker существует или READY.

## 6. Сохранение Python adapter API

Первый миграционный шаг — не переписывать BACnet/Modbus/MQTT адаптеры одновременно.

Создать transport interface, который скрывает process owner:
- `start(config)` / handshake completion;
- `request(kind, payload, timeout)`;
- `receive_events(timeout)`;
- `diagnostics()`;
- `close()` (закрывает клиентскую сессию, но не завершает worker при обычном disconnect Core).

Текущий NativeWorkerPointAdapter должен работать через interface. На переходном этапе допустимы два backend-класса в тестах, но production выбор обязан быть явным и эксклюзивным. Не делать автоматический Python fallback при недоступности Rust host.

При DEV340 первой переносится только Modbus TCP. Сохраняются существующие binding conversion, point publication, quality transitions, polling semantics и read-only policy. BACnet и MQTT переключаются отдельными этапами после parity Modbus.

## 7. StartWorker security contract

Python не должен передавать произвольный путь к executable. Host сам разрешает driver_id → package manifest → approved executable path, package version/hash, IPC contract version и capabilities из доверенного каталога.

StartWorker получает декларативный DriverSpec:
- driver_id / package id + approved version/hash;
- installation/project/station/driver_instance scope;
- конфигурацию без секретов;
- secret references из SecretStore, разрешаемые только через защищённый механизм;
- capability allowlist;
- resource limits / restart policy, выбранные host policy, а не произвольные значения клиента.

Host повторно проверяет entitlement, trust, path/hash, scope и policy. Все действия аудируются. Никаких секретов в process arguments/environment/stdout/stderr.

## 8. Состояния и качество

Разделить и отображать независимо:
- OS process: absent / starting / alive / exited;
- IPC: unconnected / ready / unresponsive / quarantined;
- protocol session: connected / degraded / disconnected;
- device reachability: reachable / timeout / unknown;
- point quality: GOOD / UNCERTAIN / BAD / COMM_LOST согласно point contract.

READY или heartbeat_ack не означает, что устройство доступно. Только успешный протокольный обмен и валидация конкретной точки могут обновлять point value/quality. При смене generation старые ответы и события fencing-ятся.

## 9. Порядок реализации DEV340+

DEV340-A — Host/API contract:
- crate host binary + service lifecycle design;
- Unix socket / Windows named pipe transport;
- single event loop owning WorkerSupervisor;
- bounded control requests, client reconnect, status inventory;
- schema/negative tests, service identity/access tests.

DEV340-B — Python client:
- RustSupervisorClient с request correlation, deadlines, reconnect;
- transport protocol adapter interface;
- no process launch from Python path;
- Core restart reattach tests.

DEV340-C — Modbus TCP migration:
- one DriverInstance → one Rust-owned C Worker;
- READY before configure/start;
- preserve point mapping, polling, read-only policy and quality;
- simulator regression Linux + Windows;
- kill/hang/restart/Core restart tests.

DEV341 — BACnet C Worker migration; DEV342 — MQTT C Worker migration.
После подтверждённого parity всех C adapters удалить NativeDriverWorker process ownership и legacy Python subprocess launcher. Не удалять до этого.

## 10. Блокирующие критерии приёмки

- Host starts before Core and survives Core restart.
- Two Core clients cannot create duplicate process owners for one DriverInstance.
- Host restart fences all old generation and stale responses.
- Duplicate StartWorker is idempotent or rejected without duplicate spawn.
- Core disconnect does not kill worker; reconnect restores status and subscriptions.
- Host shutdown kills/reaps entire process tree on Linux and Windows.
- Access control denies untrusted local users/processes.
- Corrupt/oversized frames, replay, scope mismatch, stale generation and queue overflow fail closed.
- No secret leakage in logs, argv, environment or diagnostics.
- Modbus simulator read parity, no writes, no stale GOOD and no replayed commands.
- Full Python, Rust, C, Windows/Linux CI; orphan process tests; fault injection and soak.

## 11. Текущий статус

DEV340 на этом этапе — audit/design only. Не реализованы host binary/service, local endpoint, Python RustSupervisorClient и ownership migration. До завершения DEV340-C все активные BACnet/Modbus/MQTT C Worker продолжают запускаться через Python NativeDriverWorker. Никакого production-ready заявления.
