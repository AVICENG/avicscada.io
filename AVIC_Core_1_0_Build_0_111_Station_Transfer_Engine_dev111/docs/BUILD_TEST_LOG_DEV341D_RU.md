# DEV341-D — Python Core Host Control UDS client

Дата: 30.11.2026  
Статус: client, tests and Russian docs added to branch `runtime/host-control-python-client-dev341d`; Core CI is required before acceptance.

## Реализовано

- `avic_core.runtime_host.UnixHostControlClient`.
- Read-only `ping`, `list_workers`, `worker_status`.
- Strict `avic.runtime.host` v1 request/response envelope.
- 4-byte big-endian framing and 64 KiB bounds.
- Correlation ID verification and unknown-field rejection.
- Linux-only transport; one connection per request.
- Absolute timeout deadline across connect/send/receive.
- Distinct transport, protocol and remote Host exceptions.
- No automatic retries or implicit CoreApplication startup integration.
- Unit tests for framing/operations, correlation, unknown fields, remote error mapping, oversized response, timeout and worker ID validation.

## Архитектурная сверка

- Client remains on Python Core / Engineering Control Plane.
- No Worker process ownership, restart logic or physical command capability is introduced.
- Host Control IPC remains distinct from C Worker IPC and Station Protocol.
- No Point/Signal Data Plane traffic is routed through this client.
- Runtime Host is not spawned or restarted by Core client initialization.

## Проверки

- CI run `46389742071` выявил отдельную гонку в существующем Linux Supervisor test `process_group_termination_kills_worker_descendants`: файл PID становился видимым до завершения записи, и тест иногда читал пустое содержимое. Исправлен только тест: ожидание полного валидного PID до parse; production process termination logic не менялась.
- Повторный CI для исправленного head ожидается; локальный pytest не заявляется.
- Linux-only UDS integration tests are skipped on non-Linux platforms.
- Windows Named Pipe support is not implemented.

## Не реализовано

- Windows Named Pipe client.
- CoreApplication integration and configuration provisioning.
- Bounded reconnect/backoff and inventory reconciliation service.
- Runtime Host executable/service and installer integration.
- Start/Stop/SendRequest and C Worker ownership migration.
- Production readiness is not claimed.
