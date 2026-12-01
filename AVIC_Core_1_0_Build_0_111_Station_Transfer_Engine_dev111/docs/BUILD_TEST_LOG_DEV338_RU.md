# DEV338 — IPC heartbeat в BACnet, Modbus и MQTT C Workers

Дата: 29.11.2026  
Ветка: `drivers/c-worker-heartbeat-dev338-rebased`  
База: DEV337 inbound dispatcher, commit `b44e657bb4ba65d7ccb5d363af36a12a616a69b6`.

## Реализовано

1. BACnet C Worker: добавлен READY-gated `heartbeat` → `heartbeat_ack`.
2. Modbus TCP/RTU C Worker: добавлен тот же общий IPC heartbeat handler.
3. MQTT C Worker: добавлен тот же общий IPC heartbeat handler.
4. Все три Worker требуют `handshake_version=1` и успешный driver catalog identity до heartbeat.
5. Проверяется `heartbeat_version=1`, nonce обязателен, ограничен 1..64 ASCII символами `[A-Za-z0-9_-]`; embedded NUL, пробелы и управляющие символы отклоняются.
6. ACK использует стандартный response builder: correlation_id ссылается на request message_id, scope/generation и sequence сохраняются.
7. Обработка идёт в основном IPC command loop. Отдельного thread, который мог бы подтверждать heartbeat при зависшем основном loop, нет.
8. Добавлены smoke assertions для ACK, nonce echo и correlation в Modbus, BACnet и MQTT.

## Безопасность и семантика

- Heartbeat не вызывает BACnet/Modbus/MQTT network I/O.
- Heartbeat не доказывает доступность устройства и не влияет на GOOD/BAD/COMM_LOST.
- Legacy Python initialization не включает heartbeat; старый runtime не меняется.
- Ошибка версии/nonce или попытка heartbeat до READY возвращает INVALID_HEARTBEAT.
- При зависании основного Worker command loop ACK не формируется, что позволяет Supervisor обнаружить lease timeout.

## Важное условие для Rust scheduler

Найдено временное пересечение: BACnet ReadProperty может иметь штатный timeout до 30 s, тогда как начальный heartbeat lease — 15 s. Чтобы не перезапускать Worker во время допустимой операции, будущий scheduler отправляет heartbeat только при отсутствии обычных outstanding requests. Пока выполняется команда, действует её собственный response deadline; после её завершения heartbeat возобновляется. Это условие обязательно покрыть отдельными тестами.

## Не реализовано в DEV338

- Rust Supervisor periodic heartbeat scheduler, nonce generation и ACK lease tracking.
- Отдельное подтверждение что heartbeat не может быть обработан альтернативным thread (для C workers подтверждается структурой основного command loop).
- Интеграция Rust Supervisor с DriverManager; Python NativeDriverWorker пока владеет процессами.
- Hardware soak / long-run / Windows native build acceptance.

## Проверки

Изменения добавлены и переданы в GitHub Actions; локальная C compilation не выполнялась. До успешных Linux/Windows native builds, sanitizer tests и полного Core CI не считать heartbeat готовым.
