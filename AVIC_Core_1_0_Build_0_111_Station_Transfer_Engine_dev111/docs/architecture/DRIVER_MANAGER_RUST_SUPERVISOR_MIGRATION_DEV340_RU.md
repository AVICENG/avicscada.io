# DEV340 — аудит миграции DriverManager на Rust Supervisor

Дата: 30.11.2026  
Статус: архитектурный аудит и контракт перед переносом process ownership; не является подтверждением интеграции.

## 1. Фактическое состояние исходного кода

Проверены DriverManagerService, NativeDriverWorker, C Worker adapters, Rust crate manifest/API, тест DEV219 и существующий документ интеграции.

Подтверждено:
1. Python DriverManagerService создаёт BACnet/IP, Modbus TCP/RTU и MQTT adapters и управляет polling/event sessions.
2. C Worker adapters используют NativeWorkerPointAdapter.
3. NativeDriverWorker содержит subprocess.Popen, владеет stdin/stdout/stderr, reader threads, IPC очередями и shutdown процесса.
4. Rust WorkerSupervisor уже содержит process containment, IPC framing/validation, correlation, READY, watchdog, durable epoch и heartbeat, но Cargo crate объявлен только как library.
5. Нет host binary/service, локального control endpoint, Python client или Core reattach/reconciliation.
6. Тест DEV219 подтверждает отсутствие Rust worker registration; это не подтверждает миграцию.
7. Recovery также частично дублируется в Python adapters:
   - Modbus `NativeWorkerPointAdapter._ensure_worker_available()` сам закрывает/перезапускает NativeDriverWorker, увеличивает generation и ведёт собственный backoff.
   - BACnet `BacnetCWorkerPointAdapter` ведёт собственные generation/restart_attempts/restart_not_before отдельно для ключа (host, port, device instance), то есть его process granularity отличается от одной DriverInstance.
   - MQTT `MqttCWorkerPointAdapter` имеет отдельный restart scheduler/loop, health probe и собственный backoff.
   Это не просто subprocess launcher migration: три adapter-level recovery реализации должны быть удалены/переведены на наблюдение Supervisor status, иначе после миграции появятся два конкурирующих Recovery Policy Engine.
8. Текущая топология Worker отличается по протоколам: Modbus/MQTT — один process на DriverInstance; BACnet — несколько Worker на адресуемый device key внутри одного DriverInstance. DEV340 должен явно закрепить эту гранулярность в WorkerSpec/WorkerId, lifecycle inventory и point binding mapping. Не сводить BACnet к одному процессу без доказанной пропускной способности/изоляции.

**Вывод:** C Worker process ownership и часть recovery policy остаются в Python. Ни один production worker пока не переведён под Rust. Нельзя запускать одновременно NativeDriverWorker и Rust WorkerSupervisor для одного Worker.

## 2. Главная коллизия: Supervisor не должен быть дочерним процессом Core

Нельзя создавать отдельный WorkerSupervisor на каждый adapter или запускать host как дочерний процесс Python Core:
- Core restart потеряет client ownership и может создать orphan/duplicate worker;
- несколько Core/station instances смогут открыть независимые владельцы;
- durable epoch и lock защищают один state directory, но не заменяют service ownership;
- mutable WorkerSupervisor должен иметь один сериализованный event loop;
- Python Point Runtime остаётся единственным владельцем point values/quality.

Целевое решение: отдельный долгоживущий Rust Runtime host, запускаемый Service Manager/установщиком независимо от Python Core. Он сохраняет C Workers при перезапуске Core. Core переподключается и сверяет desired state с фактическим inventory.

## 3. Границы ответственности

| Область | Единственный владелец |
|---|---|
| C Worker OS process, stdin/stdout/stderr, process tree | Rust Runtime host |
| READY, heartbeat, deadlines, generation, restart/quarantine | Rust Runtime host |
| DriverInstance, config, RBAC, licensing, audit | Python AVIC Core |
| Point bindings, conversion, point value/quality, Point Runtime | Python AVIC Core |
| Field protocol semantics | соответствующий C Worker |
| KNX/xknx | отдельная Python/XKNX интеграция |

Python не получает PID/pipe handles и не запускает C executable напрямую.

### Worker granularity — обязательное уточнение
- Modbus TCP/RTU: текущая модель — один C Worker на DriverInstance.
- MQTT: текущая модель — один C Worker на DriverInstance.
- BACnet/IP: текущая реализация создаёт Worker на каждый ключ устройства (host, UDP port, device instance) внутри DriverInstance.
- Rust Worker inventory и host API должны сохранять эти границы изоляции. WorkerId должен быть стабильным для logical worker key, а generation — монотонным для конкретного logical worker. Stop одного BACnet device worker не должен затрагивать соседние устройства той же DriverInstance.

## 4. Локальный control plane

Разделить два IPC слоя:
- C Worker ↔ Rust Supervisor: существующий `avic.driver.ipc` v1, его wire semantics не меняются.
- Python Core ↔ Rust Runtime host: отдельный versioned host-control API v1.

Транспорт:
- Linux: Unix domain socket с service-account ownership и строгими permissions.
- Windows: named pipe с явным DACL, доступ только AVIC service identity и разрешённому Core identity.
- Не использовать открытый TCP listener, даже loopback, как основной local control plane.

Host API: StartWorker, StopWorker, WorkerStatus, SendRequest, ReceiveEvents, RuntimeDiagnostics, ListWorkers. Каждая операция имеет request_id/correlation, deadline, строгую схему, размерные лимиты, client identity и installation/project/station/driver_instance scope. Неизвестные операции/поля отклоняются. Очереди ограничены. StopAll — только привилегированная admin/service операция.

Python не передаёт произвольные shell-команды, executable paths или secrets в argv/environment/logs. Host самостоятельно разрешает driver package → approved executable path/hash/version/capabilities из доверенного каталога.

## 5. Жизненный цикл и восстановление Core

1. Service Manager запускает Rust Runtime host при загрузке ОС.
2. Host получает durable state dir и exclusive lock, восстанавливает epoch.
3. Python Core подключается к локальному endpoint и проверяет installation identity/peer identity.
4. Core загружает DriverInstance inventory и сверяет desired state с фактическим runtime inventory.
5. Для совпадающей DriverInstance выполняет reattach к существующему worker/generation; повторный StartWorker не создаёт второй процесс.
6. При изменении конфигурации — staged stop/reconfigure/start с fencing старой generation. Не replay-ить старые write commands.
7. Обычный disconnect/stop Python Core не завершает C Worker. Host продолжает владеть им согласно runtime policy.
8. После reconnect Core восстанавливает subscriptions, получает свежие значения и заново подтверждает quality; старые события не переводятся в GOOD.

Persisted DriverInstance.state=RUNNING не является доказательством, что worker существует или READY. Desired state и observed state должны быть раздельны.

## 6. Сохранение Python adapter API

Первым создать transport interface: start/configure, request(kind,payload,timeout), receive_events, diagnostics, close. close закрывает client session, но не убивает worker при обычном Core disconnect.

NativeWorkerPointAdapter должен использовать этот interface без изменения point conversion/publication и quality. На переходе два backend допустимы только в тестах; production backend выбирается явно и эксклюзивно. Автоматический Python fallback при недоступном Rust host запрещён.

Первая миграция — только Modbus TCP. Сохранить binding conversion, point publication, polling semantics, read-only policy и quality transitions.

Перед удалением recovery из adapters зафиксировать все текущие поведения:
- Modbus: adapter-level `_ensure_worker_available`, restart attempts, backoff и generation должны стать только отображением Rust Supervisor recovery status.
- BACnet: per-device worker map и независимые device generations сохранить; adapter больше не принимает решения о spawn/restart.
- MQTT: удалить adapter restart loop/health probe как владельца процесса; health/heartbeat/process recovery принадлежат Rust, protocol session reconnect остаётся C Worker responsibility.
Нельзя оставить ни один adapter-level restart loop, который способен самостоятельно создать C Worker.

Затем отдельно BACnet, затем MQTT. KNX не включать в C worker migration.

## 7. StartWorker security

Host повторно проверяет driver_id, package trust, executable path/hash, IPC contract, scope, capability allowlist, entitlement и restart/resource policy. Python передаёт декларативный DriverSpec, а не произвольный executable path. Секреты передаются через отдельный SecretStore-backed protected mechanism, не через argv/env/stdout/stderr/diagnostics. Все операции аудируются.

## 8. Состояния и качество

Разделить:
- OS process: absent / starting / alive / exited;
- IPC: unconnected / ready / unresponsive / quarantined;
- protocol session: connected / degraded / disconnected;
- device reachability: reachable / timeout / unknown;
- point quality: GOOD / UNCERTAIN / BAD / COMM_LOST.

READY/heartbeat ACK не доказывают доступность устройства. Только успешный протокольный обмен и валидация точки могут обновлять point value/quality. Старые generation fenced.

## 9. Порядок реализации

- DEV340-A: host binary/service lifecycle, local endpoint, single event loop, bounded API, status inventory, negative/security tests.
- DEV340-B: Python RustSupervisorClient, correlation/deadlines/reconnect, transport adapter interface, Core restart reattach.
- DEV340-C: только Modbus TCP ownership migration + simulator parity/fault tests на Linux/Windows.
- DEV341: BACnet C Worker migration.
- DEV342: MQTT C Worker migration.
- Удалить NativeDriverWorker process ownership только после parity всех C adapters и fault acceptance.

## 10. Блокирующие критерии приёмки

- Host starts before Core and survives Core restart.
- Two Core clients cannot create duplicate process owners for one DriverInstance.
- Host restart fences all old generations and stale responses.
- Duplicate StartWorker is idempotent or rejected without duplicate spawn.
- Core disconnect/reconnect restores worker inventory and subscriptions.
- Host shutdown reaps complete process tree on Linux and Windows.
- OS access control denies untrusted local users/processes.
- Corrupt/oversized frames, replay, scope mismatch, stale generation and queue overflow fail closed.
- No secrets in logs/argv/environment/diagnostics.
- Modbus simulator parity, no writes, no stale GOOD, no command replay.
- Full Python/Rust/C CI, orphan-process tests, fault injection and soak.

## 11. Текущий статус

DEV340-A — audit/design only. Host/service, local endpoint, Python client and process ownership migration are not implemented. BACnet/Modbus/MQTT C Workers still start through Python NativeDriverWorker. Не заявлять production readiness.
