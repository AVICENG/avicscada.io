# DEV326 — немедленная изоляция Worker при IPC backpressure

Дата: 29.11.2026  
Ветка: `runtime/supervisor-overflow-autokill-dev326`  
Статус: implementation branch; CI ожидается.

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

- Linux + Windows Rust CI ожидается.
- Локальный cargo запуск в этой сессии не выполнялся.
- CI должен подтвердить rustfmt, cargo test и Clippy; до этого acceptance не объявляется.

## Ограничения

- Это закрывает немедленное реагирование на IPC queue overflow, но не заменяет общий background watchdog/health scheduler.
- Supervisor всё ещё библиотека, не самостоятельная Windows Service/systemd daemon с локальным Control API.
- Durable supervisor epoch, authenticated READY, launch-scope binding, correlation registry и полная интеграция Python DriverManager остаются открытыми.
- Не удалять Python NativeDriverWorker до полной миграции и E2E acceptance.

## Решение

DEV326 — отдельное усиление process containment/backpressure. Зелёный уровень пока не присваивается.
