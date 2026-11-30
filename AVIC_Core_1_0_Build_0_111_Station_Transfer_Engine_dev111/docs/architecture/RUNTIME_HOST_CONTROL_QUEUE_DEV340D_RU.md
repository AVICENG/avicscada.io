# DEV340-D — единый bounded command queue Runtime Host

## Назначение

Подготовить единственную точку входа к Rust WorkerSupervisor для будущих локальных IPC transports. Ни один transport connection thread не получает прямой доступ к Supervisor.

## Реализовано

- `HostControlRuntime::start` запускает owner thread и создаёт единственный `WorkerSupervisor` непосредственно внутри него. Сам Supervisor не пересекает границу потоков; это сохраняет Windows HANDLE ownership и не требует небезопасного Send.
- `HostControlClient` — cloneable submission handle; все копии используют один bounded queue.
- Queue capacity ограничена 128 командами.
- `submit` не блокируется в ожидании свободного места: при переполнении возвращает `QueueFull`.
- Пустые и превышающие 64 KiB запросы отклоняются до помещения в очередь.
- JSON parsing и dispatch выполняются только в owner thread.
- Для каждого принятого запроса создаётся отдельный response channel.
- Некорректный JSON возвращает typed error и не завершает owner thread.
- `shutdown` ставит терминальную команду после уже принятых команд и join-ит owner thread.
- Drop также выполняет graceful shutdown и join.
- Supervisor уничтожается в его owner thread после завершения очереди.

## Границы безопасности

- Это внутрипроцессный dispatcher, не IPC endpoint.
- Он не аутентифицирует peer и не предоставляет межпроцессную границу безопасности.
- Future UDS/Named Pipe handlers должны выполнять peer authentication/ACL до submit.
- Не передавать PID, executable path, shell args или handles через Host Control API.
- Не добавлять блокирующий доступ к Supervisor из transport threads.
- Queue capacity ограничивает число ожидающих команд; body limit ограничивает размер каждой команды. При 128 * 64 KiB верхняя граница queued request bodies — около 8 MiB, без учёта channel/allocator overhead.

## Не реализовано

- Unix Domain Socket listener и socket filesystem permissions.
- Windows Named Pipe listener и explicit DACL/client identity validation.
- Service daemon/OS service lifecycle.
- Python client, reconnect, reattach и desired/observed reconciliation.
- Worker start/stop и перенос process ownership из Python.
- Durable queue: после аварийного завершения Host незавершённые read-only запросы теряются, что допустимо; никакие команды управления в этой фазе не принимаются.

## Проверки

Unit tests добавлены для:
- нескольких client handles, использующих один dispatcher;
- ping и worker inventory;
- rejection empty/oversized frames;
- invalid JSON без падения owner thread;
- graceful shutdown.

GitHub Actions Linux/Windows и Core CI должны подтвердить сборку. Локальные тесты не заявляются.


## Дополнение: автономный watchdog в Host owner loop

В DEV341-E Host Control owner loop дополнен автономным вызовом `WorkerSupervisor::watchdog_tick()`:
- watchdog вызывается перед обработкой каждого запроса, поэтому непрерывная очередь запросов не должна вытеснять recovery цикл;
- при отсутствии запросов owner loop просыпается по bounded интервалу 100 ms и выполняет watchdog независимо от опроса Python Core;
- Supervisor остаётся в том же единственном owner thread; отдельный поток не получает доступ к WorkerSupervisor;
- shutdown и disconnect очереди завершают loop штатно.

Это закрывает только запуск watchdog cycle в dispatcher. Production Runtime Host executable/service, конфигурационная загрузка доверенных WorkerSpec, события/журнал watchdog и Start/Stop API остаются отдельными этапами. Фактическое восстановление Worker в production не объявляется готовым до интеграционных fault-injection тестов.
