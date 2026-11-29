# AVIC System Runtime — целевая интеграция Rust Supervisor
Дата: 29.11.2026
Статус: архитектурное решение для реализации; не является подтверждением production readiness.

## 1. Целевая цепочка

`C protocol worker <-> Rust System Runtime <-> Python AVIC Core`

- **C Worker** — единственный исполнитель прикладного сетевого протокола (BACnet/IP, Modbus TCP/RTU, MQTT и последующие протоколы). Он не владеет конфигурацией AVIC и не публикует точки напрямую.
- **Rust System Runtime** — единственный владелец OS-процесса C Worker, его stdin/stdout/stderr, IPC-сессии с worker, watchdog, завершения дерева процессов, рестартов и runtime-метрик.
- **Python Core** — владелец DriverInstance, конфигурации, RBAC, лицензирования, аудита, point bindings, качества и authoritative Point Runtime. Python не создаёт и не завершает C Worker напрямую.

Запрещено иметь два независимых process supervisor или скрытый fallback на Python launcher.

## 2. Сохранение wire contract

Внутренний протокол C Worker ↔ Runtime сохраняет `avic.driver.ipc` v1:
- 4-байтовый big-endian размер кадра;
- JSON envelope UTF-8, максимум 1 MiB;
- обязательные поля и UUID согласно `avic_core/drivers/ipc.py`;
- scope: installation/project/station/driver_instance;
- worker_id и generation;
- sequence monotonic guard;
- correlation_id для request/response.

Rust передаёт кадры как непрозрачные валидируемые транспортные сообщения. Он не декодирует BACnet/Modbus/MQTT payload и не изменяет их семантику. Входящий поток от C проверяется по envelope, scope, worker_id, generation и sequence до передачи Python. Python повторно проверяет полномочия и binding перед Point Runtime.

## 3. Единственная точка владения процессом

Rust Runtime должен предоставлять Python локальный управляющий endpoint с версионированными операциями:
- StartWorker: подписанный/проверенный путь из доверенного каталога, аргументы и полный DriverInstance scope;
- StopWorker и StopAll;
- WorkerStatus и RuntimeDiagnostics;
- RestartPolicy configuration, применяемая только Runtime;
- IPC bidirectional stream для команд, ответов и асинхронных событий.

Python не передаёт произвольные команды shell. Запуск — только абсолютный путь к проверенному executable, `shell=false`, минимальное окружение, ограниченные аргументы и лимиты ресурсов. Rust не принимает от Worker команд на изменение конфигурации, RBAC или Point Runtime.

## 4. Потоки и backpressure

- Отдельные независимые задачи/потоки читают stdout и stderr C Worker. Ни один pipe не остаётся без читателя.
- stdout является только IPC transport; stderr — ограниченный диагностический буфер с redaction/запретом секретов.
- Ограниченные очереди для request, response и event.
- Потеря telemetry/sample допустима только при явной политике drop/coalesce и счётчике потерь.
- Потеря lifecycle, fault, discovery, command response или critical event приводит к fencing сессии и состоянию DEGRADED/ERROR, не к молчаливому drop.
- Каждый запрос имеет единый deadline на отправку и ответ. Таймаут, повреждённый кадр, sequence regression, identity mismatch или EOF немедленно фехтуют generation.

## 5. Generation fencing и restart

- Новая generation создаётся только после подтверждённого завершения старого процесса и его дерева.
- Ответы старой generation не могут быть переданы в Python и не могут обновить Point Runtime.
- Restart с exponential backoff + jitter, ограничением частоты, circuit breaker и диагностикой причин.
- После restart требуется полный handshake → configure → start → RUNNING; до успешного RUNNING точки остаются BAD_COMMUNICATION/UNCERTAIN согласно существующей модели качества.
- Протокольная ошибка/Modbus exception/BACnet Error не является сама по себе основанием перезапускать процесс. Restart — только при process/IPC failure.

## 6. Завершение дерева процессов

- Linux: отдельная process group/session; TERM → bounded wait → KILL → wait/reap всей группы.
- Windows: Job Object с kill-on-job-close и запретом breakaway; graceful stop → bounded wait → terminate job.
- Если завершение дерева не подтверждено, новый процесс той же DriverInstance не запускается. Состояние — fenced/error, причина видна оператору.
- Drop Rust object не должен оставлять orphan worker.

## 7. Безопасность

- Локальный endpoint доступен только локальному AVIC Core service account; Unix socket permissions / Windows named-pipe ACL.
- У каждого управляющего запроса строгая схема, размер и deadline.
- Секреты не помещаются в argv, environment, логи, crash dump или диагностические сообщения. Для секретов — отдельный защищённый канал/SecretStore integration.
- Runtime проверяет разрешённые каталоги бинарных файлов и package trust; Python Core остаётся источником разрешения запуска конкретного DriverInstance.
- C Worker работает в read-only режиме; discovery не выполняет записи в полевые устройства.

## 8. Порядок миграции без временного fallback

1. Реализовать Rust process host, IPC proxy и локальный управляющий endpoint с контрактными тестами.
2. Реализовать Linux process group и Windows Job Object containment.
3. Перевести один Modbus C Worker на Rust ownership, сохранив Python adapter и Point Runtime без изменения протокольной семантики.
4. Прогнать fault injection и полный C/Python regression на Linux и Windows.
5. Перевести BACnet C Worker; затем MQTT C Worker на тот же Rust transport.
6. Перевести KNX только после отдельного решения о его драйверном исполнителе; не подменять его протокольный стек.
7. Удалить прямой subprocess launcher из Python только после доказанного parity всех используемых C Worker adapters. До миграции активный production путь явно помечен как legacy и не смешивается с новым Rust runtime.
8. После удаления legacy пути добавить архитектурный тест, запрещающий прямой запуск C worker из Python.

Ни один этап не считается production-ready без полного CI Linux + Windows, тестов симулятора, отрицательных IPC/fault-injection тестов и проверки отсутствия orphan processes.

## 9. Обязательная матрица приёмки

- Start/stop/restart/stop-all; duplicate worker; invalid executable; permission denied.
- Child crash, hang, stdout flood, stderr flood, stdin backpressure, EOF, truncated header/body, oversized frame, invalid UTF-8/JSON.
- Wrong contract/version, scope mismatch, worker_id mismatch, stale generation, duplicate/out-of-order sequence, correlation mismatch.
- Queue full: telemetry policy vs critical event fail-closed.
- Restart storm, backoff/jitter, circuit breaker, old process not reaped.
- Process tree/grandchild cleanup Linux and Windows.
- Python Core restart while Runtime/Worker is alive; Runtime restart while Core is alive; graceful host shutdown.
- Modbus TCP simulator, Modbus RTU serial fixture, BACnet/IP simulator, MQTT broker simulator.
- No field writes; no stale/duplicate Point Runtime publication; quality transitions and audit trail.
- C native build, CTest, ASan/UBSan/LSan where supported, Python regression, Rust fmt/test/Clippy.

## 10. Текущая фактическая граница

DEV295 содержит Rust lifecycle MVP, но не реализует локальный endpoint, IPC proxy, background watchdog, process-tree containment или Python DriverManager integration. Python `NativeDriverWorker` сейчас сам создаёт subprocess и владеет IPC v1. Следовательно, цепочка C → Rust → Python ещё не реализована и не должна рекламироваться как готовая. Этот документ фиксирует целевую архитектуру и критерии, по которым будет выполняться миграция.
