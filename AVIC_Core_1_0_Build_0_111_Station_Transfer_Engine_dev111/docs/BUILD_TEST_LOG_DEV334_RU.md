# DEV334 — единая неблокирующая политика восстановления Supervisor

Дата: 29.11.2026
Ветка: `runtime/single-recovery-policy-dev334`
База: DEV332 (аудит коллизий)

## Изменения кода

1. Старый `ManagedWorker::restart()` больше не выполняет `thread::sleep` и не создаёт новый процесс самостоятельно. Он только фиксирует завершение, закрывает старые I/O потоки и планирует backoff. Фактический запуск выполняет только `watchdog_tick()`.
2. Публичный `restart_if_exited()` сохранён как совместимый API, но теперь он ставит восстановление в очередь Supervisor вместо синхронного перезапуска.
3. Добавлены типизированные классы отказов `WorkerFailureClass` и политика `RecoveryDisposition`.
4. ProcessExit/ResponseTimeout/ResourceExhaustion относятся к bounded restart; TransportUnavailable — к деградации; ProtocolViolation/SecurityViolation — к карантину; OperatorStop — к остановке.
5. Некорректный IPC envelope, identity/scope/generation/sequence/correlation mismatch и ошибка framing теперь переводят Worker в Quarantined и завершают процесс. Watchdog не перезапускает карантинный Worker.
6. Добавлены тесты классификации, карантина и единственного неблокирующего пути рестарта.

## Важные ограничения

- Это первый этап объединения recovery path, не вся Recovery Policy Engine.
- Транспортная деградация пока только классифицирована; BACnet/Modbus/MQTT reconnect остаётся ответственностью соответствующего протокольного runtime.
- READY handshake не реализован: после spawn состояние остаётся Starting.
- Startup deadline и heartbeat lease ещё не реализованы.
- Quarantine пока не имеет административного API подтверждённого разблокирования; до него восстановление возможно только через контролируемое удаление/повторную регистрацию Worker или перезапуск Supervisor по безопасной процедуре.
- Supervisor daemon и автозапуск Windows Service/systemd ещё не реализованы.
- Реальная интеграция C Worker через Rust Supervisor ещё не выполнена; Python NativeDriverWorker остаётся владельцем существующих C процессов.

## Проверки

После создания PR должны пройти AVIC Rust Supervisor CI на Linux и Windows (tests, rustfmt, Clippy), а также AVIC Core CI. До завершения Actions результат не считается подтверждённым. Аппаратные тесты и soak tests не выполнялись.

## Критерий приёмки DEV334

- Нет второго blocking restart implementation.
- Ошибки IPC trust boundary не попадают в автоматический restart loop.
- Обычные process/response faults идут через один watchdog/backoff path.
- Соседние Worker не блокируются и не перезапускаются из-за отказа одного Worker.
