# DEV327 — привязка IPC к доверенному scope Worker

Дата: 29.11.2026  
Ветка: `runtime/supervisor-scope-fence-dev327`  
Статус: Rust Supervisor CI PASS на Linux + Windows; полная AVIC Core CI ожидается.

## Цель

Исключить приём корректно сформированного IPC v1 сообщения, если оно пришло от другого installation/project/station/driver instance/worker. Форматная проверка и generation fence сами по себе не доказывают принадлежность сообщения запущенному экземпляру.

## Изменения

- Добавлен неизменяемый `WorkerScope` в Rust IPC контракт: installation_id, project_id, station_id, driver_instance_id, worker_id.
- `WorkerScope` проверяет непустые и ограниченные scope-идентификаторы; worker_id обязан быть UUID.
- `WorkerSpec` теперь обязан содержать `expected_scope`, переданный доверенным инициатором запуска.
- `ManagedWorker.accept_inbound_frame` выполняет точное сравнение всех пяти полей envelope с trusted launch scope до проверки generation/sequence и до передачи кадра потребителю.
- Несовпадение любого поля завершает обработку IPC как protocol fault; вызывающий путь изолирует Worker fail-closed.
- Добавлены регрессионные тесты для cross-install/project/station/driver/worker mismatch и некорректного trusted scope.

## Проверки

- GitHub Actions Rust Supervisor CI run #45 / ID `46286935819` — **success** на Linux и Windows.
- Linux: rustfmt PASS; `cargo test --all-targets` — **29 passed, 0 failed, 2 ignored**; Clippy PASS.
- Windows 2025: rustfmt PASS; `cargo test --all-targets` — **32 passed, 0 failed, 2 ignored**; Clippy PASS.
- Полная AVIC Core CI run #1316 / ID `46286935856` на момент записи ещё pending; её результат не подменяется Rust CI.
- Локальный cargo запуск в этой сессии не выполнялся.

## Границы текущей реализации

- Это проверка входящих envelope. Проверка исходящих сообщений, correlation registry и ограничение допустимых message kinds остаются следующим шагом.
- WorkerScope задаётся при запуске, но внешний защищённый Control API, проверка полномочий инициатора и durable supervisor epoch ещё не реализованы.
- Не считать этот этап authenticated READY handshake.
- Python DriverManager пока сохраняет старое владение subprocess через NativeDriverWorker; миграция на Rust Supervisor ещё впереди.
- Не удалять Python процессный путь до сквозной parity/E2E acceptance.

## Решение

DEV327 закрывает критический разрыв привязки входящего IPC к launch descriptor. Зелёный уровень Supervisor пока не присваивается.
