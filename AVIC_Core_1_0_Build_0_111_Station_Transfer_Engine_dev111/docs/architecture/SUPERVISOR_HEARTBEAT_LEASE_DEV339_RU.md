# DEV339 — Supervisor Heartbeat Lease (RU)

## Назначение

DEV339 добавляет в Rust Supervisor периодическую проверку отзывчивости основного IPC command loop C Worker. Это проверка процесса/IPC, а не проверка доступности BACnet/Modbus/MQTT устройства.

Heartbeat не выполняет сетевой запрос к контроллеру, не меняет quality точки и не выставляет GOOD. Состояние процесса, IPC loop, протокольной сессии, доступности устройства и качества точек остаются разными измерениями.

## Контракт и расписание

- Heartbeat разрешён только после успешного READY для текущего поколения Worker.
- Период по умолчанию: 5 секунд.
- Lease timeout по умолчанию: 15 секунд.
- Запрос: kind=heartbeat, payload содержит heartbeat_version=1 и nonce.
- Ответ: kind=heartbeat_ack, correlation_id равен message_id запроса, payload содержит heartbeat_version=1 и тот же nonce.
- ACK принимается только для активного correlation_id текущего поколения; nonce и версия сверяются строго.
- Непрошенный, просроченный, повторный, некоррелированный ACK или неверный nonce считается нарушением IPC-протокола и ведёт к quarantine.
- Внутренний heartbeat_ack потребляется Supervisor и не попадает в пользовательский inbound mailbox.

## Защита от ложных срабатываний

Heartbeat отправляется только когда нет обычных outstanding IPC requests. Это важно: штатная операция BACnet ReadProperty или Modbus может иметь собственный допустимый timeout до 30 секунд, который длиннее heartbeat lease. Пока такая операция выполняется, heartbeat не запускается и не может ошибочно перезапустить исправный Worker. Deadline обычного запроса остаётся самостоятельным механизмом контроля.

Таймеры lease и request deadlines используют монотонный Instant. Поле sent_at формируется в UTC RFC3339 только для IPC-конверта; оно не используется для вычисления timeout.

## Восстановление

Heartbeat timeout выделен отдельным событием WatchdogAction::HeartbeatTimedOut и классом WorkerFailureClass::HeartbeatTimeout. Он проходит через уже существующий единый путь: изоляция дерева процессов → закрытие IPC → очистка correlation/mailbox → bounded backoff → новый generation → новый READY handshake. Восстанавливается только соответствующий Worker; соседние Worker не затрагиваются.

Неверный ACK не вызывает автоматический restart: Worker помещается в Quarantined, поскольку нарушение nonce/correlation является нарушением доверия к IPC.

## Ограничения DEV339

- Реализован scheduler/lease в библиотеке Rust Supervisor, но не создан production daemon/service loop. Вызов watchdog_tick() должен быть встроен в будущий постоянно работающий Supervisor host.
- Фактическое владение C Worker процессами из Python DriverManager ещё не мигрировано. До DEV340 Rust Supervisor не является единственным production-владельцем процессов.
- Heartbeat доказывает отзывчивость главного IPC command loop, но не гарантирует здоровье вспомогательных потоков MQTT и не доказывает доступность полевого устройства.
- Не выполнены реальные аппаратные испытания, длительный soak, отключение питания и сетевые fault-injection тесты.
- Это не криптографическая аутентификация Worker. READY identity/correlation и heartbeat nonce — проверки целостности протокольного диалога в доверенном локальном IPC канале, не замена подписи/аутентификации.

## Приёмочные сценарии

1. Ready Worker без обычных запросов получает heartbeat и подтверждает его nonce.
2. Hung command loop без ACK истекает по 15-секундной lease и уходит в per-Worker recovery.
3. Обычный запрос, включая длительный BACnet запрос, подавляет heartbeat до завершения своего собственного deadline.
4. Неверный nonce, неправильная версия, неожиданный response kind, stale correlation или ACK старого поколения приводят к quarantine/fencing.
5. ACK не попадает в прикладной mailbox и не воспринимается Core как телеметрия.
6. Потеря одного Worker не останавливает соседние Worker.
