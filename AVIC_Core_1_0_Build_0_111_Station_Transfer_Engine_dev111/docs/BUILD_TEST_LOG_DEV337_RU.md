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

## Совместимость Modbus READY

В предыдущем AVIC Core CI на базе DEV335 выявлен устаревший тест: он ожидал общий `driver_id=modbus`, хотя negotiated C Worker возвращает конкретный catalog ID `modbus-tcp`. Каталог DriverManager и C Worker контракт используют `modbus-tcp` / `modbus-rtu`; тест синхронизирован с TCP catalog ID. Это не изменение поведения Worker.

## Важные границы

- Это диспетчеризация и безопасная маршрутизация входящих кадров, не heartbeat.
- Watchdog пока не отправляет heartbeat и не продлевает lease.
- Supervisor daemon/control loop ещё должен регулярно вызывать `watchdog_tick()`.
- Python NativeDriverWorker пока остаётся владельцем C Worker процессов.
- Требуются Linux/Windows Rust CI и полный AVIC Core CI; локальный cargo запуск здесь не выполнялся.


## CI DEV337 — промежуточный результат

- Windows Rust CI выявил только несоответствие `rustfmt` в двух строках диспетчера; форматирование исправлено отдельным коммитом.
- Из-за format gate тесты и Clippy в этом Windows job были пропущены; требуется новый прогон на актуальном HEAD.
- Linux Rust job и AVIC Core matrix ещё не завершены.
- Это не считается успешной приёмкой.


## Дополнительная регрессия из-за строгого IPC чтения

Первый полный Rust test run после включения watchdog dispatcher показал два отказа тестов восстановления. Причина не в Supervisor: старые child fixtures запускали Rust test harness с `--nocapture`, который печатал служебный текст в stdout. Dispatcher корректно трактовал этот текст как невалидный IPC и изолировал тестовый процесс. Фикстуры заменены на тихие OS sleep процессы (/bin/sleep и cmd.exe + ping с перенаправленным stdout); stdout теперь содержит только IPC. Удалены старые stdout-пишущие child test fixtures. Требуется повторный Linux/Windows Rust CI.


## CI DEV337 — Linux/Windows test result и Clippy

- На commit `ffd444e` Rust unit tests прошли: Linux 43/43, Windows 46/46.
- Clippy остановил оба job на трёх одинаковых `manual_ok_err` предупреждениях в dispatcher receive branches.
- Код упрощён до `recv_timeout(...).ok()` / `try_recv().ok()`; семантика bounded receive сохранена.
- После упрощения receive branches Rust CI прошёл на Linux и Windows: Linux 43/43 теста, Windows 46/46 тестов; rustfmt и Clippy прошли на обеих платформах.
- Полный AVIC Core CI по-прежнему pending; приёмка DEV337 остаётся условной до его завершения.
