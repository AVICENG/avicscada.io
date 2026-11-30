# DEV341-E — Windows Runtime Host Named Pipe listener

Дата: 30.11.2026  
Статус: Windows-only listener and integration tests added to `runtime/host-control-named-pipe-dev341e`; Windows CI is required before acceptance.

## Реализовано

- Windows-only `host_control_named_pipe` module.
- Local pipe name validation with fixed AVIC prefix; remote UNC names rejected.
- Runtime Host process TokenUser SID is checked against configured Host SID before binding.
- DACL generated from explicit Host service user SID + AVIC Core client user SID allowlist.
- First instance protection via `FILE_FLAG_FIRST_PIPE_INSTANCE`.
- Remote clients rejected via `PIPE_REJECT_REMOTE_CLIENTS`.
- Client identity verified after receipt of one bounded, deadline-limited frame but before JSON parsing or dispatch. Windows `ImpersonateNamedPipeClient` is called only after the client has written; `OpenThreadToken` / `GetTokenInformation(TokenUser)` SID is compared with the exact allowlist.
- Impersonation reverted and token handles released on all normal/error paths.
- Fixed 1..16 named-pipe instances; overlapped connect/read/write and absolute request deadline.
- Shutdown event interrupts pending overlapped I/O; no blocking synchronous pipe read in worker loop.
- One read-only request per connection, dispatched only through HostControlClient.
- Windows API features enabled in windows-sys for Security Authorization, FileSystem and overlapped I/O.

## Архитектурная сверка

- Host Control IPC remains distinct from C Worker IPC and Station Protocol.
- No hot Point/Signal Data Plane routing through Supervisor.
- No direct WorkerSupervisor access from transport threads.
- Single-owner dispatcher remains sole Host operation executor.
- Only read-only API v1 operations; process lifecycle mutation and Worker ownership migration are not included.

## Тесты добавлены

- First pipe instance prevents duplicate pipe-name precreation.
- Authorized client token SID completes read-only ping.
- Client whose token SID is not in allowlist is disconnected before request dispatch.
- Invalid SID and non-local pipe names are rejected.

## Проверки

- Windows Rust CI for this branch is pending; local Windows build is not claimed.
- Linux build excludes the module through `cfg(windows)`.
- No Windows Service/installer or real AVIC service-account acceptance is claimed.

## Не реализовано

- Python Windows Named Pipe client.
- Windows Service host executable, service registration and recovery policy integration.
- Installer provisioning for Host/Core service SIDs and DACL.
- TokenGroups service-SID support; current contract uses TokenUser user SID.
- Start/Stop/SendRequest, C Worker lifecycle migration and production readiness.


## Дополнение DEV341-F — autonomous watchdog owner loop

- Изменён `host_control_runtime.rs`: watchdog теперь выполняется в единственном Supervisor owner thread перед каждой командой и по таймауту ожидания очереди (100 ms).
- Это устраняет зависимость watchdog от запросов Python Core: при простое Host цикл продолжает проверять процессы, heartbeat и дедлайны.
- Отдельный watchdog thread не создаётся; ownership WorkerSupervisor не меняется.
- Результат CI для этого изменения ожидается на актуальном commit SHA.
- Не реализовано в этом изменении: Runtime Host executable/OS service, trusted WorkerSpec registry/config loader, Start/Stop IPC operations, persistent event sink и end-to-end Core restart acceptance.


### Исправление по Windows CI — client impersonation ordering

Windows CI показал, что impersonation до первой записи клиента в Named Pipe завершается отказом. Порядок исправлен: сервер принимает только один ограниченный frame (до 64 KiB, с абсолютным deadline), затем проверяет TokenUser SID и только после успеха разбирает JSON и отправляет запрос в HostControl dispatcher. Неавторизованный клиент не достигает parsing/dispatch. Тест отказа принимает штатный Windows ERROR_NO_DATA (233) при закрытии server pipe.

CI на commit 4e4dd5ec ожидается; результат предыдущего запуска на 660c6f96: Windows unit tests 71 passed, 2 failed именно из-за прежнего порядка impersonation; Linux rustfmt прошёл.
