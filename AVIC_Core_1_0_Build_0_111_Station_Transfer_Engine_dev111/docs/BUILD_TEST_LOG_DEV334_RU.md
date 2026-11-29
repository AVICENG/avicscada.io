# DEV334 — единая неблокирующая политика восстановления Supervisor

Дата: 29.11.2026
Ветка: `runtime/single-recovery-policy-dev334-ready`
База: DEV333 C Worker READY compatibility (PR #50).

## Изменения

1. Удалён конкурирующий blocking restart implementation: `ManagedWorker::restart()` больше не выполняет `thread::sleep` и не создаёт процесс.
2. `restart_if_exited()` сохранён как совместимый API: он только фиксирует отказ и планирует bounded backoff. Фактический spawn выполняет только `watchdog_tick()`.
3. Добавлены типизированные `WorkerFailureClass` и `RecoveryDisposition`: process exit/response timeout/resource exhaustion → bounded restart; transport unavailable → degraded; protocol/security violation → quarantine; operator stop → stop.
4. Любая ошибка IPC framing или проверок envelope (identity/scope/generation/sequence/correlation/READY) переводит Worker в Quarantined. Карантинный Worker исключён из watchdog restart.
5. Событие `ProcessSpawned` заменяет прежнее ошибочное `Restarted` после spawn. Процесс остаётся Starting до correlated READY; spawn больше не выдаётся за успешное восстановление.
6. Добавлены тесты единственного restart path, классификации отказов и невозможности автоматического восстановления quarantine.

## Согласование с READY

Этот этап основан на PR #49/#50. После каждого restart C Worker обязан заново пройти initialize/READY. DEV334 не обходит handshake и не переводит Starting в Ready самостоятельно. Наличие PID или живого процесса не считается готовностью.

## Ограничения

- `RecoveryDisposition::MarkDegraded` пока задаёт классификацию, но конкретные BACnet/Modbus/MQTT transport reconnect реализуются в соответствующих C Worker.
- Startup deadline и heartbeat lease ещё не реализованы.
- Quarantine operator-clear API и durable audit event ещё впереди.
- Supervisor daemon, Windows Service/systemd и production Control API не реализованы.
- C Worker пока не запущены из реального DriverManager через Rust Supervisor; Python NativeDriverWorker остаётся текущим владельцем процессов.
- Аппаратные тесты и длительный soak test не выполнялись.

## Проверки

CI должен подтвердить Rust tests/rustfmt/Clippy на Linux и Windows и полный AVIC Core CI. Локальный cargo запуск не выполнялся; до завершения GitHub Actions тестовый статус считается ожидающим.

## Критерии

- Один механизм планирования и запуска восстановления.
- Никаких блокирующих sleep в API рестарта.
- Ошибки доверия IPC не перезапускаются автоматически.
- ProcessSpawned не трактуется как READY.
- Повторный READY обязателен для каждой новой generation.
