# DEV337 — единый входящий IPC dispatcher

Дата: 29.11.2026  
Ветка: `runtime/supervisor-inbound-dispatcher-dev337`  
База: DEV336 design, commit `5b8fcf38191035e086fc56b034cb2c15f85a189d`.

## Изменения

1. Добавлен единый метод `ManagedWorker::dispatch_inbound`: только он читает raw inbound Receiver, проверяет framing, trusted scope, generation, sequence, correlation и READY.
2. Watchdog теперь неблокирующе дренирует входящую очередь и помещает проверенные кадры в общий bounded mailbox.
3. Публичный `receive_frame` забирает сообщения из того же mailbox; отдельного второго потребителя pipe receiver больше нет.
4. Mailbox ограничен 128 кадрами и 4 MiB; переполнение приводит к изоляции только соответствующего Worker и проходит по его bounded recovery path (не превращается в trust quarantine).
5. При restart mailbox и счётчик байтов очищаются, чтобы кадры предыдущей generation не попадали потребителям.
6. Обработка тайм-аута оставлена watchdog recovery path; malformed/untrusted IPC переводит Worker в quarantine.
7. Добавлен тест: watchdog принимает валидный async sample, сохраняет его в общий mailbox, `receive_frame` получает тот же кадр; teardown очищает mailbox.

## Важные границы

- Это диспетчеризация и безопасная маршрутизация входящих кадров, не heartbeat.
- Watchdog пока не отправляет heartbeat и не продлевает lease.
- Supervisor daemon/control loop ещё должен регулярно вызывать `watchdog_tick()`.
- Python NativeDriverWorker пока остаётся владельцем C Worker процессов.
- Требуются Linux/Windows Rust CI и полный AVIC Core CI; локальный cargo запуск здесь не выполнялся.
