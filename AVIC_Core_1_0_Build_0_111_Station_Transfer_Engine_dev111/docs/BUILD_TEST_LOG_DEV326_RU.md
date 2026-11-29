# DEV326 — немедленная изоляция Worker при IPC backpressure

Дата: 29.11.2026  
Ветка: `runtime/supervisor-overflow-autokill-dev326`  
Статус: Rust Supervisor CI PASS на Linux + Windows; полная AVIC Core CI ожидается.

## Цель

Закрыть остаточный риск DEV322: overflow flag устанавливался немедленно, но process tree завершался только при следующем вызове status/receive API. При отсутствии polling Worker мог продолжить писать в stdout и заблокироваться на заполненном OS pipe.

## Изменения

- `ProcessContainment::terminate_tree()` теперь явно завершает всю process boundary:
  - Linux: SIGKILL по отрицательному process-group ID.
  - Windows: `TerminateJobObject`; KILL_ON_JOB_CLOSE остаётся дополнительной защитой.
- `ProcessContainment` хранится через `Arc`, чтобы stdout reader мог безопасно завершить собственное дерево Worker независимо от вызовов Core API.
- При заполнении inbound queue reader устанавливает overflow fault и сразу вызывает terminate_tree; не ждёт status()/receive_frame().
- Отключение receiver без overflow не считается причиной убивать Worker.
- Добавлен cross-platform regression test: искусственно заполненная bounded queue приводит к завершению Worker процесса в пределах deadline.
- Linux/Windows process-tree tests используют прямой terminate_tree API.

## Проверки

- GitHub Actions Rust Supervisor CI run #41 / ID `46286637443` — **success** на Linux и Windows.
- Linux: rustfmt PASS; `cargo test --all-targets` — **27 passed, 0 failed, 2 ignored**; Clippy PASS.
- Windows 2025: rustfmt PASS; `cargo test --all-targets` — **30 passed, 0 failed, 2 ignored**; Clippy PASS.
- Полная AVIC Core CI run #1312 / ID `46286637506` на момент записи ещё pending; её результат не подменяется Rust CI.
- Локальный cargo запуск в этой сессии не выполнялся.

## Ограничения

- Это закрывает немедленное реагирование на IPC queue overflow, но не заменяет общий background watchdog/health scheduler.
- Supervisor всё ещё библиотека, не самостоятельная Windows Service/systemd daemon с локальным Control API.
- Durable supervisor epoch, authenticated READY, launch-scope binding, correlation registry и полная интеграция Python DriverManager остаются открытыми.
- Не удалять Python NativeDriverWorker до полной миграции и E2E acceptance.

## Решение

DEV326 — отдельное усиление process containment/backpressure. Зелёный уровень пока не присваивается.
