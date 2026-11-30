# DEV341-E — Windows Named Pipe listener для Runtime Host

## Архитектурная сверка

Проверено по принятым в `main` документам:
- `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`;
- `docs/architecture/ARCHITECTURE_CHANGE_GATE_RU.md`;
- DEV341-A Local IPC design;
- DEV341-B Host Control framing;
- DEV340-D bounded single-owner dispatcher;
- DEV341-C Linux UDS listener.

## Назначение и границы

Windows Named Pipe — второй platform transport только для Host Control IPC (Python Core ↔ Rust Supervisor). Он не используется для C Worker Data/Control IPC и не проксирует Worker ↔ Station Runtime Data Plane.

Transport threads не получают `WorkerSupervisor`; все корректные запросы передаются через `HostControlClient` в bounded single-owner dispatcher.

## Безопасность

- Только локальное имя `\\.\pipe\avic-runtime-host-<installation-id>`; UNC/remote pipe names отвергаются.
- `PIPE_REJECT_REMOTE_CLIENTS` запрещает удалённых клиентов на уровне Windows pipe.
- Первый instance создаётся с `FILE_FLAG_FIRST_PIPE_INSTANCE`, чтобы обнаружить уже занятое/подменённое имя.
- Host service user SID сверяется с реальным TokenUser SID процесса Runtime Host.
- DACL строится из точного Host service user SID и allowlist AVIC Core service user SIDs; широкие Everyone/Users ACE не добавляются.
- После получения одного ограниченного и deadline-limited frame выполняется `ImpersonateNamedPipeClient`, чтение TokenUser SID и точная проверка allowlist. До успешной проверки запрещены JSON parsing и dispatch. Это учитывает требование Windows: клиент должен сначала записать данные в pipe, чтобы сервер мог impersonate его.
- Impersonation обязательно завершается `RevertToSelf`; token и SID buffers освобождаются.
- Named Pipe использует overlapped I/O, bounded число instances и абсолютный request deadline.

## Протокол

- Host Control v1 framing: 4-byte big-endian length + UTF-8 JSON, 1..65536 bytes.
- Один запрос на одно подключение.
- Read-only operations: ping, list_workers, worker_status.
- Bounded dispatcher submission, correlation ID, host_busy/host_unavailable/deadline_exceeded.
- Нет произвольных команд, запуска процессов, секретов или управления физическими выходами.

## Ограничения

- Это listener transport foundation, не Windows Service и не installer.
- Python Windows Named Pipe client ещё не реализован.
- Нет CoreApplication integration, reconnect/reconciliation и запуска Host при старте Windows.
- Нет Start/Stop/SendRequest и миграции C Worker ownership.
- Security acceptance на реальном Windows service account и installation ACL требуется отдельно.
- SID allowlist на этом этапе сопоставляет именно TokenUser SID. Настройка должна указывать user SID service account; membership-only service SID требует отдельного расширения TokenGroups.

## Acceptance

- Windows CI: cargo check/test, rustfmt, Clippy.
- Integration tests: first-instance collision, authorized ping, client TokenUser SID rejection, invalid SID and non-local pipe name.
- Отдельно после listener: Python Windows client, Windows Service/installer, ACL provisioning, restart/recovery and soak acceptance.
