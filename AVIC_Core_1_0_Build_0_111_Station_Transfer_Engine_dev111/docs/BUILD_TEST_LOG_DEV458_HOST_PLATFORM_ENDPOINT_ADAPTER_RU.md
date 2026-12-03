# DEV458 — HostPlatformEndpointAdapter

## IMPLEMENTED

- Добавлен платформенно-нейтральный `HostPlatformEndpointAdapter`, который оборачивает существующие Linux UDS и Windows Named Pipe реализации `DataPlaneEndpointManager`.
- Добавлены platform constructors:
  - Linux: `unix_uds(Arc<Mutex<WorkerUdsEndpointManager>>, StationMonotonicClock)`;
  - Windows: `windows_named_pipe(Arc<Mutex<WorkerNamedPipeEndpointManager>>, StationMonotonicClock)`.
- Добавлен `with_runtime_client(...)`, который получает копию того же `StationMonotonicClock` из `HostStationRuntimeControlAdapter`. Независимый Host clock origin не создаётся.
- Перед делегированием endpoint activation проверяются worker ID, artifact generation, runtime epoch и lease deadline через opaque `TrustedWorkerIngressBinding`.
- Добавлен явный `cleanup(worker_id)`, делегирующий платформенный disarm.
- Существующие platform managers сохраняют собственную проверку OS peer identity / service account ACL: Unix credentials и Windows Named Pipe PID/SID.
- Добавлен unit test shared-clock forwarding и cleanup.

## TESTED

Unit test добавлен, но не запускался. Linux/Windows build и platform ACL E2E не подтверждены.

## NOT ACCEPTED

- Production composition root ещё должен передавать `HostPlatformEndpointAdapter::with_runtime_client` вместе с тем же `HostStationRuntimeControlAdapter`.
- Не подтверждён CI exact HEAD.
- Не подтверждены Linux UDS и Windows Named Pipe positive E2E под реальными сервисными аккаунтами.
