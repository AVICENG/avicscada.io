# DEV341-C — Linux UDS listener для Runtime Host

## Статус

Реализация первого Linux transport increment. Это не production-ready Host IPC: Windows Named Pipe, Python client, OS service/installer, полноценный multi-platform acceptance и ownership migration остаются отдельными этапами.

## Архитектурная сверка

Проверено по:
- `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`;
- `docs/architecture/ARCHITECTURE_CHANGE_GATE_RU.md`;
- DEV341-A Local IPC design;
- DEV341-B Host Control framing;
- DEV340-D single-owner bounded dispatcher.

Соответствие:
- Host Control IPC остаётся отдельным от C Worker IPC и Station Protocol.
- UDS обслуживает только Host Control API v1 и не проксирует Worker/Data Plane.
- Transport не получает `WorkerSupervisor`; все запросы передаются через `HostControlClient` в bounded owner queue.
- Supervisor остаётся в единственном owner thread.
- Доступ проверяется до чтения запроса через Linux `SO_PEERCRED` с точной парой UID/GID из allowlist.
- Runtime directory требует реальный каталог без symlink, владельца Host UID и mode 0700; socket проверяется на владельца/type/inode и mode 0600.
- Существующий socket path не удаляется автоматически. Stale cleanup запрещён до подтверждения exclusive Host lock/epoch.
- Используются framing DEV341-B (4-byte big-endian + UTF-8 JSON, 64 KiB), bounded queue, fixed connection workers и absolute I/O deadline.
- Перегрузка закрывается предсказуемым `host_busy`; недоступность Host и timeout имеют отдельные error codes.
- Начальная поверхность API остаётся read-only: ping, list_workers, worker_status. Start/Stop/SendRequest не добавляются.

## Реализация

- Linux-only module `host_control_uds`, не включаемый в Windows build.
- Secure bind с проверкой runtime directory, socket owner/mode и inode guard.
- Peer authentication через `SO_PEERCRED`; разрешается только точная allowlist UID/GID.
- Fixed-size connection worker pool (1..32) и bounded accept queue.
- Один read-only request на соединение в этом первом increment; клиент открывает новое соединение на следующий запрос.
- Absolute deadline применяется к чтению frame, ожиданию bounded dispatcher и записи ответа.
- Любая ошибка peer credential verification приводит к отказу только конкретного соединения, а не остановке Host.
- Socket path удаляется при штатном завершении только если он всё ещё указывает на тот же socket inode, созданный данным listener.

## Намеренные ограничения

- Только Linux AF_UNIX stream; Windows Named Pipe будет отдельным этапом с DACL, remote-client rejection, first-instance protection и token verification.
- Нет stale socket cleanup: при существующем пути bind fail-closed.
- Нет Python client, reconnect/backoff и inventory reconciliation.
- Нет systemd/Windows Service или installer integration.
- Нет Start/Stop/SendRequest API и нет миграции владения C Workers.
- Нет loopback TCP fallback.
- Не заявляется production readiness или полная security acceptance.

## Acceptance для этого этапа

- Linux CI: compile, fmt, Clippy и unit tests.
- Тесты private socket permissions/lifecycle, existing path refusal, insecure directory rejection, symlink rejection и read-only ping roundtrip through authenticated peer + bounded owner dispatcher.
- Отдельно в следующих этапах: unauthorized peer integration test, slow-client/deadline and overload tests, process restart/reconnect, soak and OS service tests.
