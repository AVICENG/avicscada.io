# DEV332 — аудит коллизий жизненного цикла Supervisor

Дата: 29.11.2026
Базовая ветка: `runtime/supervisor-watchdog-dev331`

## Назначение

Зафиксировать пересечения между существующим ручным управлением Worker, новым Watchdog, IPC-ошибками и будущим READY/heartbeat до расширения runtime. Это аудит архитектурных рисков, а не заявление о завершённой реализации исправлений.

## Подтверждённые коллизии

### C1. Два механизма перезапуска

В `WorkerSupervisor` одновременно доступны `restart_if_exited()` → `ManagedWorker::restart()` и периодический `watchdog_tick()` → `watchdog_start_if_due()`.

Старый путь использует блокирующий `thread::sleep(backoff)`, имеет собственные переходы состояний и обработку лимита попыток. Новый путь использует deadline и неблокирующий цикл. При сохранении обоих как равноправных production API политика восстановления расходится и может зависеть от того, какой вызывающий код первым обработал отказ.

**Решение:** единый внутренний Recovery Policy Engine. Ручной запрос restart должен только ставить команду в очередь/план, а фактическая остановка, fencing, backoff и spawn должны проходить через один state machine. Удаление старого API — только после миграции клиентов и тестов.

### C2. Spawn ошибочно воспринимается как восстановление

В DEV331 `watchdog_start_if_due()` возвращает `WatchdogAction::Restarted` сразу после успешного `spawn_child_io()`. При этом lifecycle остаётся `Starting`; комментарий `lifecycle_state()` прямо указывает, что READY handshake ещё не интегрирован.

**Решение:** различать события `ProcessSpawned`, `ReadyAccepted`, `StartupTimedOut` и `Quarantined`. До успешной проверки READY Worker не считается доступным для Core/драйверных операций. Успешный spawn не сбрасывает restart budget и не считается восстановлением.

### C3. Фатальные IPC-ошибки обходят Recovery Policy

В `receive_frame()` нарушения схемы, scope, generation, sequence и correlation приводят к `worker.stop()`. `stop()` устанавливает `stopped = true` и состояние `Stopped`; Watchdog намеренно пропускает остановленные Worker. Таким образом, protocol fault не проходит через общий путь отказа и не получает единообразной диагностики/политики.

**Решение:** разделить управляемую остановку, временный отказ и нарушение безопасности. Ошибка целостности/идентичности должна изолировать процесс и переводить его в `Quarantined` либо в контролируемый отказ с обязательным операторским решением — автоматический бесконечный рестарт после нарушения доверия недопустим. Временные transport faults могут использовать bounded recovery. Причина и классификация должны сохраняться.

### C4. Inbound overflow имеет отдельный путь изоляции

`isolate_inbound_overflow()` убивает process tree и переводит lifecycle в `Exited`; затем Watchdog может увидеть завершённый процесс и назначить восстановление. Этот путь близок к общей политике, но пока не оформлен как единое типизированное событие отказа.

**Решение:** преобразовать overflow в классифицированный failure reason и передать в единый Recovery Policy Engine. Проверить, что повторное наблюдение уже завершённого процесса не приводит к двойному учёту попытки/события.

### C5. Нет startup deadline и heartbeat lease

После spawn процесс может оставаться в `Starting` сколько угодно, если не завершается и не имеет просроченного request. Watchdog не выявляет молча зависший процесс без outstanding request.

**Решение:** отдельные startup deadline и heartbeat lease с монотонным progress counter. READY принимается только в текущем generation, для ожидаемого scope и проверенной идентичности. Просрочка запуска/lease должна проходить через классифицированный recovery path.

### C6. Статус Running не равен READY

`ManagedWorker::status()` возвращает `WorkerState::Running`, если процесс жив, даже когда lifecycle остаётся `Starting`. Потребители могут ошибочно интерпретировать process-alive как service-ready.

**Решение:** разделить process state и readiness state в публичном статусном контракте. Нельзя представлять `Running` как подтверждение готовности; добавить явные `Starting/Ready/Degraded/Unresponsive/Quarantined` сведения.

## Инварианты после исправления

1. Только один state machine владеет остановкой, fencing, backoff, spawn и restart budget.
2. Spawn не равен READY; доступность начинается только после проверенного handshake.
3. Нарушение доверия не лечится автоматическим слепым рестартом: применяется quarantine.
4. Транспортный отказ, процессный crash, heartbeat timeout, startup timeout и IPC security fault имеют разные failure classes.
5. Один Worker не блокирует recovery других Worker.
6. Все переходы и причины отказа журналируются с worker_id и generation; секреты и payloads не попадают в журнал.
7. Старые поколения и просроченные команды не принимаются после восстановления.

## Порядок реализации

1. Свести причины отказа к типизированной модели и единым переходам state machine.
2. Убрать блокирующий restart из production path; временно оставить совместимый API как планирующий фасад, если он нужен внешним клиентам.
3. Добавить startup deadline и корректную семантику статуса.
4. Интегрировать READY на базе доверенного launch descriptor, проверенного SHA-256 исполняемого файла, приватных stdin/stdout pipe, ожидаемых scope/generation и корреляции. Не называть это криптографической аутентификацией, пока не будет отдельного challenge-response с защищённым секретом.
5. Добавить heartbeat lease и монотонный progress counter.
6. Добавить тесты для security quarantine, повторного overflow, гонки ручного restart/watchdog, зависшего старта и зависшего Worker без запросов.

## Граница

Этот документ фиксирует реальные коллизии DEV331 и обязательные критерии следующего изменения. Он не утверждает, что READY, heartbeat, daemon loop, Windows Service или production recovery уже реализованы.


## Статус устранения коллизий после DEV334

- C1 — **устранено в DEV334**: `restart_if_exited()` только планирует bounded backoff; единственный путь spawn — `watchdog_tick()`. Блокирующий `thread::sleep` из API рестарта удалён.
- C2 — **устранено**: событие `ProcessSpawned` не означает READY; lifecycle остаётся `Starting` до correlated READY.
- C3 — **устранено в основном пути**: ошибки IPC framing, scope/generation/sequence/correlation и READY переводят Worker в `Quarantined`; просроченный response deadline остаётся под контролем watchdog.
- C4 — **частично**: inbound overflow изолирует process tree и передаёт процессный отказ watchdog; типизированная причина ResourceExhaustion пока не является единственным источником всех recovery events.
- C5 — **устранено на уровне процесса**: startup deadline и heartbeat lease; heartbeat только после READY.
- C6 — **устранено**: публичный статус различает Starting и Ready.
- Не завершены: durable audit для каждого recovery transition, operator-clear quarantine, daemon/control API, hardware acceptance и soak tests.
