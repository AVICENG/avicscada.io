# Журнал разработки AVIC Core 1.0 — DEV339

## Изменения

- Добавлен периодический heartbeat scheduler в Rust WorkerSupervisor: интервал 5 секунд, lease timeout 15 секунд.
- Heartbeat отправляется только в состоянии Ready и только при отсутствии обычных outstanding IPC requests.
- Реализована строгая проверка heartbeat_ack: активный correlation_id, kind, heartbeat_version=1, точное совпадение nonce и текущая generation/scope fence.
- Внутренний heartbeat_ack потребляется Supervisor и не передаётся в прикладной mailbox.
- Добавлены отдельные HeartbeatSent / HeartbeatTimedOut и WorkerFailureClass::HeartbeatTimeout.
- Timeout проходит через существующую изоляцию процесса и bounded recovery path; нарушение ACK/correlation приводит к quarantine.
- Для sent_at используется UTC RFC3339; все deadline вычисляются по монотонному времени Instant.
- Добавлены тесты валидного ACK, неверного nonce, подавления heartbeat при обычном запросе и per-Worker timeout recovery.

## Проверки

- Код отправлен в GitHub ветку runtime/heartbeat-lease-dev339.
- Автоматический CI DEV339 ожидает запуска/завершения. До результата CI компиляция и тесты не считаются подтверждёнными.
- DEV338 C Worker CI: 27 jobs завершились success на Windows/Linux, включая BACnet/Modbus/MQTT, sanitizers и Python 3.11–3.13.
- DEV337 full Core CI имел один сбой интеграционного теста test_dev196_bacnet_fbd_fan_publish.py: тест ожидал 200, но runtime корректно вернул 409, поскольку Fan Status имела BAD_COMMUNICATION. Успешный DEV338 run прошёл тот же Python набор; failed jobs DEV337 отправлены на повтор.

## Ограничения

- Нет production Supervisor daemon/service loop; watchdog_tick() пока вызывается хостом.
- Python DriverManager всё ещё владеет реальными C Worker процессами; миграция ownership — отдельный DEV340.
- Heartbeat подтверждает только отзывчивость главного IPC loop, не доступность контроллера и не health всех auxiliary threads.
- Нет аппаратного acceptance и длительного soak/fault-injection.

## Статус

DEV339 — реализация на ветке, не принята до полного CI Linux/Windows и Core. Не объявлять production-ready.
