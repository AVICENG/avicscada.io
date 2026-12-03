# DEV454 — Epoch revoke и защита уже поставленной телеметрии

Дата: 2026-12-03  
Ветка: `work/bacnet-ip-rust-runtime-dev442`  
PR: #145 (Draft, не объединять)  
Коммит реализации теста: `a6a96649e1c5938495a6ffa4fc211ed5fc8abd37`

## Цель

Зафиксировать и проверить гонку: доверенный telemetry batch принят в `WorkerIngressHub`, затем Control Binding отозван до вызова `publish_next`. Старый batch не должен попасть в Point Runtime.

## Проверенная существующая реализация

### IMPLEMENTED — Control Binding

- `ControlBindingRegistry::prepare` требует `descriptor.epoch` строго больше последнего epoch для данного `driver_instance_id`.
- `worker_ready` принимает только точный `ProcessIdentity`, ранее сохранённый в `process_started`.
- `activate` разрешён только из `BindingState::Ready`; lease создаётся при активации.
- `revoke` переводит binding в `Revoking` и немедленно удаляет authenticated key из активной записи.
- Резервирование DriverInstance сохраняется до `confirm_process_reaped`; истечение lease само по себе не освобождает владельца.

### IMPLEMENTED — Runtime admission

- Station выдаёт opaque `TrustedWorkerIngressBinding` только для Active binding с неистёкшим lease.
- `validate_worker_ingress_binding` сверяет текущие состояние, station, worker, artifact generation, epoch, session и полный `ProcessIdentity`, а также lease.
- Owner-thread `EnqueueActiveBatch` заново получает текущий Active binding и сравнивает `ProcessIdentity` до вызова `enqueue_trusted_batch`.
- `publish_point_from_binding` повторно проверяет Active session, worker, artifact generation, epoch и lease непосредственно перед Point Runtime.

## DEV454 — ИЗМЕНЕНО

Добавлен fault-injection unit test:

`queued_trusted_batch_is_quarantined_after_session_revoke`

Сценарий:
1. Создать активный binding и поставить trusted batch в очередь.
2. Отозвать session до drain.
3. Вызвать `publish_next`.
4. Проверить `SessionNotAdmitted`, quarantine, отсутствие изменения Point Runtime и освобождение queued budget.

Файл:
`rust/avic-system-runtime/src/worker_ingress.rs`

## Endpoint lifecycle gap — НЕ ЗАКРЫТ

Проверенный интерфейс `DataPlaneEndpointManager` в `host_control.rs` пока предоставляет `create_endpoint` и `commit`; у `DataPlaneEndpointLease` есть `descriptor` и `cleanup`, но нет явных `disarm`, `arm(Active binding)` и `revoke`.

В Linux `WorkerUdsEndpointManager` хранит в активной записи PID и artifact generation, но не полный tuple сессии/epoch/ProcessIdentity. Reconcile создаёт listener при наличии Active binding и удаляет его, когда binding недоступен. Это fail-closed admission, но не явный endpoint lease state machine с точным binding identity.

Windows Named Pipe transport также требует отдельной проверки и увязки endpoint lifecycle с тем же контрактом.

## Результат проверки

- SPECIFIED: revoke должен запрещать как новый приём, так и публикацию уже поставленного batch.
- IMPLEMENTED: повторная проверка текущего binding на enqueue и publish уже существует.
- IMPLEMENTED: добавлен тест на revoke между enqueue и publish.
- TESTED: **не подтверждено**. После коммита GitHub Actions workflow runs и combined status для этого SHA вернули пустые результаты; локальный Rust test run в этой сессии не выполнялся.
- ACCEPTED: **нет**. До exact-HEAD CI и endpoint lifecycle fault-injection не принимать как закрытый production gate.

## Следующий этап

1. Увязать Linux UDS и Windows Named Pipe endpoint lifecycle с opaque Active binding.
2. Хранить и сравнивать полный endpoint binding tuple: worker, artifact generation, epoch, session и ProcessIdentity.
3. Обеспечить disarm/revoke до restart и запрет arm до Active lease.
4. Добавить тесты epoch restart, PID/start-token mismatch и endpoint arm до READY.
5. Только после этого менять блокирующий `StartDriverInstance` на асинхронную state machine.

`StartDriverInstance` и его текущий blocking wait в этом DEV454 изменены не были.
