# DEV334 — heartbeat/lease и обнаружение зависшего Worker

Дата: 29.11.2026  
Ветка: `runtime/supervisor-heartbeat-dev334`  
Статус: Rust Supervisor CI PASS Linux/Windows для heartbeat/startup; единый recovery path и quarantine исправления внесены после collision audit; повторный CI ожидается.

## Изменения

- В `RestartPolicy` добавлены startup timeout, heartbeat interval и response lease с проверкой безопасных границ.
- Процесс обязан перейти из `Starting` в `Ready` до startup deadline (15 секунд по умолчанию); просроченный или запоздалый READY отвергается.
- После READY Supervisor начинает периодически отправлять ping только при отсутствии других незавершённых запросов.
- Ping использует UUID v4, UTC RFC3339 timestamp, trusted scope, active generation и следующий IPC sequence.
- Для heartbeat применяется отдельный response timeout; он не смешивается с timeout записи в stdin.
- Pong принимается только при совпадении с текущим heartbeat correlation ID.
- При получении pong сбрасывается lease; непарный или неверно коррелированный pong считается IPC fault.
- При истечении lease или startup deadline срабатывает Watchdog: process containment, bounded backoff, новый generation, независимое восстановление.
- Startup timeout по умолчанию 10 секунд, настраивается в RestartPolicy.
- Устранён второй blocking restart path: `restart_if_exited()` только планирует backoff, spawn выполняет только `watchdog_tick()`.
- Событие после spawn называется `ProcessSpawned`; оно не означает READY.
- Добавлены типизированные `WorkerFailureClass` и `RecoveryDisposition`; протокольные/security/framing нарушения переводят Worker в Quarantined, а не в auto-restart.
- C BACnet, Modbus и MQTT Workers отвечают correlated `pong`.
- Добавлены тесты отправки heartbeat только после READY, принятия pong, рестарта после истечения lease, рестарта процесса без READY, единственного неблокирующего recovery path, классификации отказов, quarantine и изоляции соседнего Worker.
- Добавлены native round-trip ping/pong проверки в Modbus, BACnet и MQTT тестах.

## Предварительные границы и коллизии

- DEV334 ответвлён от DEV333; использует уже согласованный negotiated READY и legacy Python compatibility.
- Heartbeat не меняет поведение Python `NativeDriverWorker`: legacy клиент не отправляет ping.
- Ping/pong не является отдельным транспортом и использует общий IPC v1 envelope.
- Heartbeat не запускается до READY, чтобы не считать живой, но неинициализированный процесс исправным.

## Проверки

- Предыдущий Rust Supervisor CI run #93 (`46296910753`) подтвердил базовый heartbeat/startup код: Linux 42 passed / 2 ignored, Windows 45 passed / 2 ignored; rustfmt и Clippy PASS.
- После интеграции единого recovery path, quarantine и orphan process-tree correction требуется новый Rust CI Linux/Windows.
- Полная AVIC Core CI и C native builds должны пройти повторно после последнего commit; старые run results не считаются подтверждением нового head.
- Локальные cargo/pytest запуски в этой сессии не выполнялись.

## Ограничения

- Startup deadline реализован; безопасный повтор initialize/configure/start после рестарта ещё не реализован.
- После рестарта Supervisor поднимает новый процесс в `Starting`, но не переотправляет initialize/configure/start и не восстанавливает безопасный runtime config.
- Не реализованы daemon/service, Control API, DriverManager migration и полный C→Rust→Python E2E.
- Heartbeat проверяет отзывчивость IPC, а не гарантирует сетевую доступность полевого устройства.

## Решение

DEV334 добавляет активную проверку жизни процесса и обнаружение зависания без необходимости ждать прикладного запроса. Production readiness не заявляется.
