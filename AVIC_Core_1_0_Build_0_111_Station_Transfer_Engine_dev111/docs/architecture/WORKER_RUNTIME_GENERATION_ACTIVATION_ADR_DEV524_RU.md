# ADR DEV524 — Разделение Artifact Generation и Runtime Generation при запуске C Worker

**Статус:** Proposed; обязательный архитектурный gate перед production UDS / Named Pipe provisioning.

## Контекст

AVIC использует два независимых поколения:

- `artifact_generation` — поколение скомпилированной конфигурации Station / Worker Artifact;
- `runtime_generation` — монотонное поколение конкретного запуска Worker, назначаемое только Rust `WorkerSupervisor`.

Эти значения не взаимозаменяемы. `runtime_generation` создаётся в `WorkerSupervisor::start_with_lease` из Supervisor epoch и счётчика запусков Worker. Он может отличаться от `artifact_generation` уже при первом старте и обязательно меняется при рестарте.

## Выявленный разрыв текущей интеграции

1. `provision_driver_instance_transaction` передаёт `PreparedWorkerInstance.artifact_generation` в `DataPlaneEndpointManager::create_endpoint`.
2. Текущий endpoint descriptor содержит поле `generation`, которое C Worker включает в Data Plane frames.
3. `WorkerIngressHub` и Station Runtime проверяют активную Runtime binding по поколению, выданному Supervisor.
4. `HostControlOperation::StartDriverInstance` пока вызывает обычный `supervisor.start`, а не staged `start_deferred` → READY → provisioning barrier.
5. Поэтому нельзя считать текущую выдачу endpoint descriptor завершённой интеграцией: descriptor, сформированный до запуска, не имеет доказанного соответствия фактическому `runtime_generation`.

До устранения разрыва нельзя заявлять успешную сквозную телеметрию BACnet/IP или Modbus TCP. Нельзя подменять runtime generation значением artifact generation.

## Принятое направление

### ProvisionDriverInstance — подготовка Artifact и Runtime lane

1. Host разрешает только доверенный immutable Station Artifact по `manifest_id + manifest_sha256`.
2. Проверяет, что protocol соответствует доверенному Worker profile, а point IDs точно совпадают с ID в point bindings.
3. Получает production admission approval.
4. Регистрирует Runtime lane с тем же точным point allowlist.
5. Сохраняет manifest digest и point bindings в Prepared instance.
6. Может зарезервировать endpoint resource/path, но не публикует Worker descriptor с выдуманным или подставленным `runtime_generation`.
7. Endpoint lease остаётся Host/Runtime-owned и не передаётся IPC-клиенту.

### StartDriverInstance — staged activation

1. Rust Supervisor запускает Worker через `start_deferred`: только INITIALIZE, затем ожидание аутентифицированного READY.
2. После READY Host получает:
   - `runtime_generation` из Supervisor;
   - PID, start token и executable digest из живого OS process handle через `ready_process_identity`.
3. Host/Station Runtime выполняют authenticated PrepareBinding → WorkerReady → ActivateBinding для точных Worker ID, process identity и runtime generation.
4. Endpoint manager активирует зарезервированный endpoint с тем же `runtime_generation` и проверенной process identity. Linux использует kernel peer credentials; Windows — kernel PID и TokenUser SID.
5. Host строит финальный configure payload из сохранённых Artifact point bindings и свежего Runtime endpoint descriptor.
6. Host вызывает `inject_config_before_configure`, затем `resume_startup`.
7. Supervisor подтверждает CONFIGURED и RUNNING. Только после этого Host durable-переходом фиксирует ACTIVE.
8. Любой timeout, несовпадение identity/generation или неопределённый результат rollback переводит инстанс в fail-closed состояние; endpoint и Runtime binding не освобождаются при неуспешном STOP/reap.

### Restart / Stop

- Каждый новый процесс получает новый `runtime_generation`; старый endpoint/session binding немедленно fenced.
- Повторное использование Artifact generation не означает повторное использование Runtime generation.
- Endpoint lease удаляется только после подтверждённого revoke/deactivate и успешного OS process reap.
- ACK команды STOP не заменяет физическое подтверждение выхода процесса.

## Обязательные изменения реализации

- Разделить хранение point manifest и финального endpoint descriptor в `HostInstanceTable`.
- Изменить `DataPlaneEndpointManager`: резервирование endpoint отдельно от активации с `runtime_generation + ProcessIdentity`.
- Расширить узкий Station Runtime owner client командами PrepareBinding / WorkerReady / ActivateBinding / RevokeBinding с bounded deadlines.
- Перевести `StartDriverInstance` с `supervisor.start` на staged startup API.
- Не допускать CONFIGURE до успешного Runtime binding и endpoint activation.
- Компенсировать в обратном порядке; любой неуспешный компенсатор вызывает durable quarantine.
- Реализовать эквивалентный контракт для Linux UDS и Windows Named Pipe.

## Acceptance / fault-injection

1. `artifact_generation != runtime_generation`: descriptor и каждый Data Plane frame используют только runtime generation.
2. Worker restart увеличивает runtime generation; старая сессия и старый endpoint не принимают данные.
3. Подмена PID, start token, executable digest, UID/GID или SID отклоняется.
4. Runtime binding timeout до CONFIGURE не запускает протокольный опрос.
5. Endpoint activation failure не позволяет вызвать `resume_startup`.
6. CONFIGURE/START failure выполняет revoke, unregister и cleanup; при ошибке компенсации — durable quarantine.
7. ACTIVE фиксируется только после RUNNING; STOPPED — только после STOP ACK, EOF и OS reap.
8. Linux и Windows проходят одинаковую семантическую матрицу; platform-specific transport tests не заменяют общие lifecycle tests.

## Текущая реализация и ограничения

- Supervisor API `start_deferred`, `ready_process_identity`, `inject_config_before_configure` и `resume_startup` уже существуют.
- Host Control staged startup и authenticated Runtime binding handshake ещё не подключены к `StartDriverInstance`.
- Fault-injection тесты provisioning transaction добавлены, но их выполнение на точном HEAD пока не подтверждено CI.
- Этот ADR не объявляет UDS / Named Pipe production-ready и не повышает readiness драйверов.
