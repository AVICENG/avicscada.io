# DEV334 — heartbeat/lease и обнаружение зависшего Worker

Дата: 29.11.2026  
Ветка: `runtime/supervisor-heartbeat-dev334`  
Статус: Rust и C изменения внесены; CI ожидается.

## Изменения

- В `RestartPolicy` добавлены heartbeat interval и response lease с проверкой безопасных границ.
- После READY Supervisor начинает периодически отправлять ping только при отсутствии других незавершённых запросов.
- Ping использует UUID v4, UTC RFC3339 timestamp, trusted scope, active generation и следующий IPC sequence.
- Для heartbeat применяется отдельный response timeout; он не смешивается с timeout записи в stdin.
- Pong принимается только при совпадении с текущим heartbeat correlation ID.
- При получении pong сбрасывается lease; непарный или неверно коррелированный pong считается IPC fault.
- При истечении lease срабатывает уже существующий Watchdog: process containment, bounded backoff, новый generation, независимое восстановление.
- C BACnet, Modbus и MQTT Workers отвечают correlated `pong`.
- Добавлены тесты отправки heartbeat только после READY, принятия pong и рестарта после истечения lease.
- Добавлены native round-trip ping/pong проверки в Modbus, BACnet и MQTT тестах.

## Предварительные границы и коллизии

- DEV334 ответвлён от DEV333; использует уже согласованный negotiated READY и legacy Python compatibility.
- Heartbeat не меняет поведение Python `NativeDriverWorker`: legacy клиент не отправляет ping.
- Ping/pong не является отдельным транспортом и использует общий IPC v1 envelope.
- Heartbeat не запускается до READY, чтобы не считать живой, но неинициализированный процесс исправным.

## Проверки

- GitHub Actions Rust Supervisor CI и полная AVIC Core CI ожидаются.
- C native builds, Linux/Windows и sanitizers являются обязательными acceptance gates.
- Локальные cargo/pytest запуски в этой сессии не выполнялись.

## Ограничения

- Startup deadline до READY ещё не добавлен.
- После рестарта Supervisor поднимает новый процесс в `Starting`, но не переотправляет initialize/configure/start и не восстанавливает безопасный runtime config.
- Не реализованы daemon/service, Control API, DriverManager migration и полный C→Rust→Python E2E.
- Heartbeat проверяет отзывчивость IPC, а не гарантирует сетевую доступность полевого устройства.

## Решение

DEV334 добавляет активную проверку жизни процесса и обнаружение зависания без необходимости ждать прикладного запроса. Production readiness не заявляется.
