# DEV341-C — Linux Runtime Host UDS listener

Дата: 30.11.2026  
Статус: Rust CI Linux + Windows пройден на head `6d851ea86bdff827a2241d4ec5043042e4f4aa4d`. Этап имеет зелёный cross-platform compile/test baseline, но security acceptance и интеграция с реальным Host service ещё не завершены.

## Реализовано

- Linux-only `host_control_uds` module.
- AF_UNIX stream listener с абсолютным socket path из конфигурации.
- Проверка runtime directory: canonical path без symlink traversal, реальный каталог, Host UID, mode 0700.
- Socket создаётся с mode 0600 и проверяется по type, UID, device/inode и mode.
- Inode guard удаляет только тот socket, который был создан listener; замена пути не удаляется.
- Существующий socket path не очищается автоматически — fail-closed до отдельной процедуры под exclusive Supervisor epoch/installation lock.
- Peer authentication выполняется до чтения запроса через Linux SO_PEERCRED; проверяется точная allowlist UID/GID.
- Fixed-size connection pool (1..32), bounded accept queue и ограниченное число ресурсов.
- Framing использует DEV341-B: 4-byte big-endian length, UTF-8 JSON, максимум 64 KiB.
- Absolute request deadline применяется к read/dispatch/write через poll-based nonblocking I/O.
- Transport передаёт body только через HostControlClient; прямого доступа к WorkerSupervisor нет.
- Перегрузка и timeout возвращают структурированные read-only API ошибки, когда correlation ID уже проверен.
- Один запрос на соединение в первом increment.

## Архитектурная сверка

- Host Control IPC не смешан с C Worker IPC v1 или Station Protocol.
- Supervisor остаётся единственным владельцем Worker process lifecycle.
- Transport threads не вызывают Supervisor напрямую; dispatcher owner thread сохраняется.
- Нет Start/Stop/SendRequest и нет миграции DriverManager/Worker ownership.
- UDS не становится каналом горячих Point/Signal данных.
- Python Point Runtime и C Worker Data Plane не меняются.

## Тесты добавлены

- private socket mode и inode-safe cleanup;
- отказ от существующего socket path без удаления;
- отказ от runtime directory с group/other permissions;
- read-only ping roundtrip через peer credentials и bounded dispatcher;
- отказ от symlink runtime directory.

## Не реализовано / не проверено

- GitHub Actions run `46389096752`: Linux — 71 passed, 0 failed; Windows — 69 passed, 0 failed.
- На обеих платформах пройдены `cargo fmt -- --check` и `cargo clippy --all-targets -- -D warnings`.
- Это Rust CI acceptance для текущей реализации, не локальный запуск и не полная security/OS-service acceptance.
- Windows Named Pipe, DACL и client token verification.
- Python Core client, reconnect/backoff и inventory reconciliation.
- systemd/Windows Service и installer provisioning.
- stale socket recovery под durable epoch lock.
- отдельные integration tests для unauthorized UID/GID, slow-client timeout, overload и long soak.
- Start/Stop и реальная миграция C Worker ownership.
- Production readiness и hardware acceptance не заявляются.
