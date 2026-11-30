# DEV340 — аудит миграции DriverManager на Rust Supervisor (RU)

Дата: 30.11.2026  
Статус: аудит фактического кода и план следующего этапа; не является реализацией migration/production readiness.

## 1. Фактическое состояние кода

Проверены актуальные файлы avic_core/drivers/manager.py, native_worker.py, native_worker_point_adapter.py, bacnet_c_worker_adapter.py, mqtt_c_worker_adapter.py и Rust crate avic-system-runtime.

### Кто реально владеет C Worker сейчас

| Путь | Текущая реализация |
|---|---|
| Modbus TCP/RTU | DriverManagerService создаёт NativeWorkerPointAdapter; тот создаёт NativeDriverWorker; NativeDriverWorker вызывает subprocess.Popen и владеет stdin/stdout/stderr, reader threads и завершением процесса |
| BACnet/IP | BacnetCWorkerPointAdapter вызывает собственный _spawn_worker; адаптер хранит worker handles, сам выполняет _recover_worker и выбирает generation |
| MQTT | MqttCWorkerPointAdapter создаёт NativeDriverWorker и имеет собственный _schedule_restart / _restart_worker_if_due |
| KNX | Отдельный Python/xknx путь; не включать в миграцию C Worker |

**Вывод:** в production-пути процессы BACnet, Modbus и MQTT пока создаются и обслуживаются Python. Rust Supervisor не является их владельцем.

### Важное несовпадение handshake

NativeDriverWorker.start() сейчас отправляет initialize с пустым payload и ожидает initialized, затем самостоятельно отправляет configure и start.

Это legacy handshake. Он не передаёт handshake_version=1, не ожидает correlated ready и не активирует READY-gated heartbeat C Worker.

Следовательно, READY/heartbeat, реализованные в DEV333–DEV339, пока не являются действующим watchdog production C Worker. Их нельзя считать включёнными в текущем DriverManager runtime.

### Дублирующиеся recovery-политики

- NativeWorkerPointAdapter._ensure_worker_available() и _schedule_restart_retry();
- BacnetCWorkerPointAdapter._recover_worker() и собственный worker pool;
- MqttCWorkerPointAdapter._schedule_restart() и _restart_worker_if_due();
- NativeDriverWorker самостоятельно завершает subprocess и управляет IPC threads;
- Rust watchdog_tick() уже содержит отдельный recovery путь, но production host/daemon пока отсутствует.

Эти пути нельзя включать одновременно: иначе возможны двойной запуск, конкурирующее завершение, generation mismatch, повторная конфигурация и stale IPC.

## 2. Что уже есть в Rust и чего не хватает

### Есть

- WorkerSupervisor и ManagedWorker;
- проверка абсолютного пути и SHA-256 executable;
- process containment Linux process group / Windows Job Object;
- bounded stdin/stdout/stderr transport;
- единый IPC v1 envelope, scope/generation/sequence/correlation fencing;
- durable epoch и exclusive state-directory lock;
- READY handshake;
- startup deadline;
- единый watchdog/recovery policy;
- single-consumer inbound dispatcher;
- READY-gated heartbeat lease с nonce ACK (DEV339).

### Не реализовано

1. Production executable/daemon, который постоянно владеет WorkerSupervisor и вызывает watchdog_tick() по расписанию.
2. Защищённый локальный control endpoint для Python Core.
3. Версионированный control-plane контракт, отделённый от C Worker IPC v1.
4. Python Supervisor Client без subprocess.Popen и без права убивать C Worker.
5. Bootstrap lifecycle после первого старта и каждого restart: initialize → READY → configure → configured → start → RUNNING.
6. Повторный bootstrap после restart без участия прикладного polling loop.
7. Reattach к уже существующим Worker после рестарта Python Core.
8. Управление доверенным каталогом бинарных файлов и передача executable digest в launch descriptor из AVIC package/catalog.
9. Долговременное хранение безопасного bootstrap descriptor без plaintext секретов.
10. Service installation, graceful shutdown, ACL/permissions, upgrade и recovery самого Supervisor host.

WorkerSupervisor.watchdog_tick() сейчас перезапускает процесс и ждёт новый READY, но сам по себе не знает конфигурацию драйвера и не выполняет configure/start. Это обязательный разрыв, который надо закрыть до переключения ownership.

## 3. Целевая схема

Python Core / DriverManager  
    ↓ local authenticated control IPC  
Rust Supervisor Host (single owner)  
    ↓ avic.driver.ipc v1  
C Worker process

- Rust Host — единственный владелец C Worker process tree, pipe handles, IPC sequence/correlation, heartbeat, watchdog, restart, generation и fencing.
- Python DriverManager остаётся владельцем DriverInstance, RBAC, лицензий, инженерной конфигурации, point bindings, Point Runtime, quality, audit и пользовательского API.
- Python отправляет команды и конфигурацию через Supervisor Client; Python не вызывает Popen, terminate, kill, не держит pipe handles и не реализует второй watchdog.
- C Worker остаётся исполнителем протокола и не управляет AVIC Core.

## 4. Control Plane: требования к контракту

Control plane — отдельный контракт, не переиспользовать C Worker IPC envelope как RPC API.

Минимальные операции:
- host_hello / host_status — protocol version, Supervisor epoch, host readiness;
- start_worker — validated executable identity, stable worker key, полный scope, driver identity, bootstrap descriptor, restart policy;
- request — bounded opaque request/response к конкретному Worker;
- receive_events / subscribe — bounded samples, discovery, status и fault events;
- worker_status / worker_diagnostics;
- stop_worker / stop_station / stop_all;
- reattach — восстановить клиентскую подписку к уже существующему Worker без второго запуска.

Обязательные свойства:
- request_id/correlation, deadline, sequence, generation;
- ограничение размера кадров и очередей;
- локальная аутентификация через OS access control;
- fail-closed при неверной версии, scope, owner или correlation;
- ограниченные очереди событий; telemetry drop/coalesce только по явной политике, critical/lifecycle/fault events не теряются молча;
- control endpoint не доступен извне сети;
- секреты не передаются в argv/environment/logs и не записываются plaintext в durable descriptor.

Предпочтительный транспорт: Unix Domain Socket на Linux с owner-only permissions; Windows Named Pipe с явно заданным DACL, доступным только AVIC service identity. Не использовать открытый TCP listener и не полагаться на случайный порт как на механизм безопасности.

## 5. Bootstrap и restart — единый жизненный цикл

Start и restart должны проходить одну state machine:

1. Validate launch descriptor и executable SHA-256.
2. Spawn process и создать новое generation.
3. Отправить initialize с handshake_version=1.
4. Проверить correlated READY, worker_id, driver_id, package version, IPC contract version и capabilities.
5. Передать configure payload через защищённый IPC; дождаться configured.
6. Отправить start; дождаться подтверждённого RUNNING/status.
7. Только после этого опубликовать DriverInstance RUNNING и разрешить field reads.
8. После process/heartbeat recovery повторить тот же bootstrap; до успешного RUNNING качество остаётся BAD/COMM_LOST/UNCERTAIN по правилам конкретного драйвера.

Если bootstrap не завершён в deadline — ограниченный backoff и затем FailedLockout. Нельзя объявлять процесс READY только по факту успешного spawn.

Конфигурация должна храниться в памяти Supervisor host либо в защищённом хранилище с минимизацией секретов. Если Core перезапустился, host должен сохранить process ownership и безопасно принять нового клиента; не создавать второй процесс для той же stable worker key.

## 6. Миграция по протоколам

1. DEV340A — Rust Supervisor Host + control plane: daemon loop, local endpoint, bootstrap state machine, host diagnostics, service lifecycle, Python client contract и контрактные тесты.
2. DEV341 — Modbus TCP: первый production adapter migration; сохранить batch planning, decode, scaling, quality, point mapping и read-only semantics.
3. DEV342 — Modbus RTU: перенести process ownership, но serial port lease/эксклюзивность согласовать с единым владельцем; не допускать двух процессов на одном COM/tty.
4. DEV343 — BACnet/IP: сохранить pool keying по сетевым параметрам, device instance, bindings, status flags, priority/alarm semantics и discovery.
5. DEV344 — MQTT: перенести event stream, subscriptions, bounded event queues, reconnect, event loss counters и stale sample fencing.
6. DEV345 — удаление legacy Python process ownership: удалить NativeDriverWorker launcher и recovery из адаптеров только после parity/E2E acceptance всех C Workers и теста отсутствия orphan process.
7. KNX мигрировать отдельно на XKNX; не переводить его в C Worker и не объединять с данным этапом.

## 7. Коллизии и запреты

- Не запускать один Worker одновременно из Python и Rust.
- Не оставлять Python retry/restart loop после переключения на Rust ownership.
- Не допускать Python и Rust одновременного изменения generation.
- Не считать process alive, READY, RUNNING, protocol connected, device reachable и point quality одним статусом.
- Не переносить BACnet pool semantics в один универсальный Worker без проверки изоляции устройств.
- Не терять serial lease и не освобождать порт, пока подтверждённо живой Worker ещё владеет им.
- Не replay старые команды управления после reconnect/restart.
- Не отправлять heartbeat во время outstanding обычной операции.
- Не включать heartbeat до READY negotiation.
- Не считать last heartbeat ACK доказательством доступности полевого устройства.
- Не удалять legacy код до доказанного parity и fault-injection.

## 8. Приёмка

- Python Core restart: Rust host и C Worker продолжают жить; новый Core reattach без второго spawn.
- Rust host restart: старые process tree fenced/terminated, durable epoch увеличен, новый Worker получает новое generation.
- Hung worker, process crash, stdout/stderr flood, queue overflow, malformed IPC, invalid READY, timeout на configure/start.
- Network drop/recovery и controller reboot без stale GOOD и без replay старых commands.
- Linux и Windows service install/start/stop/restart/upgrade.
- BACnet, Modbus TCP/RTU, MQTT simulators и аппаратные acceptance.
- Сохранение Point Runtime values, quality transitions, alarms, diagnostics и audit.
- Full Python regression, Rust fmt/test/Clippy, C native builds/sanitizers.
- Длительный soak и проверка отсутствия orphan processes.

## 9. Вывод аудита

DEV339 закрывает heartbeat scheduler внутри Rust Supervisor library, но production heartbeat пока не включён, потому что реальный Python launcher использует legacy initialize и продолжает владеть C Worker процессами.

Следующий правильный шаг — не переносить отдельный Popen вызов в Rust, а построить независимый Supervisor Host с защищённым control plane и полным bootstrap/recovery lifecycle. После этого переводить драйверы по одному, сохраняя их прикладную семантику.
