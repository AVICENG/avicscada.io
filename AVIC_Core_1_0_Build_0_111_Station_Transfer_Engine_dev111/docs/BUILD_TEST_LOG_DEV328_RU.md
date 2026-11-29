# DEV328 — валидация исходящих IPC-команд Supervisor

Дата: 29.11.2026  
Ветка: `runtime/supervisor-outbound-ipc-dev328`  
Статус: Rust Supervisor CI PASS на Linux + Windows; полная AVIC Core CI ожидается.

## Цель

Сделать IPC двусторонне проверяемым. До DEV328 Rust Supervisor проверял длину и UTF-8 исходящего кадра, но мог отправить произвольный JSON, чужой scope, старое поколение или повторный sequence. Это оставляло обход входного протокольного контроля на командном канале.

## Изменения

- Исходящий кадр теперь разбирается как строгий IPC v1 envelope до постановки в очередь.
- Перед отправкой проверяются все пять полей trusted WorkerScope и активное поколение процесса.
- Sequence исходящего потока строго монотонный; первый пакет поколения обязан быть `initialize` с sequence=1.
- Повторный `initialize` в том же поколении запрещён.
- Исходящая команда не может содержать correlation_id: ответ Worker должен ссылаться на message_id команды.
- Sequence фиксируется только после успешной постановки кадра в bounded outbound queue.
- Sequence сбрасывается при новом процессе; generation увеличивается в существующем restart-пути.
- Тесты очереди переведены с произвольных байтов на валидные IPC v1 envelopes, включая крупные payload для проверки byte limit.

## Проверки

- GitHub Actions Rust Supervisor CI run #48 / ID `46287391902` — **success** на Linux и Windows.
- Linux: rustfmt PASS; `cargo test --all-targets` — **30 passed, 0 failed, 2 ignored**; Clippy PASS.
- Windows 2025: rustfmt PASS; `cargo test --all-targets` — **33 passed, 0 failed, 2 ignored**; Clippy PASS.
- Полная AVIC Core CI run #1319 / ID `46287391887` на момент записи ещё pending; её результат не подменяется Rust CI.
- Локальный cargo запуск в этой сессии не выполнялся.

## Границы текущей реализации

- Correlation registry для проверки входящего response.correlation_id и ограничения числа незавершённых запросов — следующий этап.
- Асинхронные события без correlation_id пока не ограничены отдельной allowlist на Rust стороне.
- Authenticated READY, durable epoch, daemon/service, защищённый Control API и Python DriverManager migration остаются открытыми.
- Нельзя объявлять Supervisor production-ready и удалять Python NativeDriverWorker до сквозной acceptance.

## Решение

DEV328 добавляет проверку исходящих команд и handshake-порядка. Это не завершает IPC security: ответная корреляция и authenticated READY остаются обязательными.
