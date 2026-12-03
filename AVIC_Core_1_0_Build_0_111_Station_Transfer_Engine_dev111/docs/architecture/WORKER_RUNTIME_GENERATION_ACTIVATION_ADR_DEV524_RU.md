# ADR DEV524 — Разделение Artifact Generation и Runtime Generation при запуске C Worker

**Статус:** Proposed; обязательный архитектурный gate перед production UDS / Named Pipe provisioning.

## Контекст

AVIC использует ровно два независимых поколения:

- `artifact_generation` — поколение скомпилированной конфигурации Station / Worker Artifact;
- `runtime_generation` — поколение конкретного процесса, назначаемое только Rust `WorkerSupervisor`.

**Каноническое представление `runtime_generation` в Control Binding — поле `BindingDescriptor.epoch`.** Это не третий счётчик: `epoch` обязан получать точное значение `WorkerGeneration::value()` из Supervisor. `BindingDescriptor.generation` несёт `artifact_generation`. Нельзя независимо инкрементировать ещё один счётчик в Control Registry или Endpoint Manager.

`WorkerGeneration` формируется Supervisor из durable `supervisor_epoch` и монотонного счётчика запусков Worker. Он меняется при каждом новом процессе, включая watchdog restart. Значение `artifact_generation` при таком рестарте может оставаться прежним.

## Выявленный разрыв текущей интеграции

1. `provision_driver_instance_transaction` передаёт `PreparedWorkerInstance.artifact_generation` в `DataPlaneEndpointManager::create_endpoint`.
2. Текущий endpoint descriptor содержит поле `generation`, которое C Worker включает в Data Plane frames; это поле должно означать `artifact_generation`, а не runtime process generation.
3. `WorkerIngressHub` сверяет `PointValue.generation` с `artifact_generation`; `ControlBindingRegistry` сверяет `epoch` с runtime process generation.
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
   - `epoch = WorkerGeneration::value()` из Supervisor (это канонический `runtime_generation`);
   - `artifact_generation` из Prepared Worker / Station Artifact;
   - PID, start token и executable digest из живого OS process handle через `ready_process_identity`.
3. Host/Station Runtime выполняют authenticated PrepareBinding → WorkerReady → ActivateBinding для точных Worker ID, process identity и runtime generation.
4. Endpoint manager активирует зарезервированный endpoint с полным tuple `worker_id + artifact_generation + epoch + session_id + ProcessIdentity` и проверенной process identity. Linux использует kernel peer credentials; Windows — kernel PID и TokenUser SID.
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
- Изменить `DataPlaneEndpointManager`: резервирование endpoint отдельно от активации с `artifact_generation + epoch + session_id + ProcessIdentity`.
- Расширить узкий Station Runtime owner client командами PrepareBinding / WorkerReady / ActivateBinding / RevokeBinding с bounded deadlines.
- Перевести `StartDriverInstance` с `supervisor.start` на staged startup API.
- Не допускать CONFIGURE до успешного Runtime binding и endpoint activation.
- Компенсировать в обратном порядке; любой неуспешный компенсатор вызывает durable quarantine.
- Реализовать эквивалентный контракт для Linux UDS и Windows Named Pipe.

## Acceptance / fault-injection

1. `artifact_generation != epoch`: Data Plane descriptor/frame несут artifact generation; Control Binding и endpoint fencing несут Supervisor epoch.
2. Worker restart увеличивает epoch; старая сессия и старый endpoint не принимают данные.
3. Подмена PID, start token, executable digest, UID/GID или SID отклоняется.
4. Runtime binding timeout до CONFIGURE не запускает протокольный опрос.
5. Endpoint activation failure не позволяет вызвать `resume_startup`.
6. CONFIGURE/START failure выполняет revoke, unregister и cleanup; при ошибке компенсации — durable quarantine.
7. ACTIVE фиксируется только после RUNNING; STOPPED — только после STOP ACK, EOF и OS reap.
8. Linux и Windows проходят одинаковую семантическую матрицу; platform-specific transport tests не заменяют общие lifecycle tests.

## Текущая реализация и ограничения

- Supervisor API `start_deferred`, `ready_process_identity`, `inject_config_before_configure` и `resume_startup` уже существуют. `WorkerGeneration::value()` является источником `BindingDescriptor.epoch`; отдельный runtime counter запрещён.
- Host Control staged startup и authenticated Runtime binding handshake ещё не подключены к `StartDriverInstance`.
- Fault-injection тесты provisioning transaction добавлены, но их выполнение на точном HEAD пока не подтверждено CI.
- Этот ADR не объявляет UDS / Named Pipe production-ready и не повышает readiness драйверов.
