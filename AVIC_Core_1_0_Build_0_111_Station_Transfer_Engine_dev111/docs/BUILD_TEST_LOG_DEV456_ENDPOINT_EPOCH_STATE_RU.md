# DEV456 — Endpoint Epoch State / UDS / Named Pipe

Дата: 2026-12-03  
PR: #145 (Draft; не объединён)  
Ветка: `work/bacnet-ip-rust-runtime-dev442`

## Архитектурная семантика поколений

Зафиксировано ровно два поколения:

- `artifact_generation` — поколение Station/Worker Artifact; Data Plane frame field `generation` сохраняет эту семантику.
- `runtime_generation` — поколение конкретного процесса Supervisor; его единственное каноническое значение в Control Binding — `BindingDescriptor.epoch = WorkerGeneration::value()`.

`epoch` не является третьим независимым счётчиком. Control Registry и Endpoint Manager не должны самостоятельно инкрементировать ещё одно runtime generation.

## IMPLEMENTED — общий endpoint contract

В `worker_ingress.rs` добавлены:

- `EndpointBindingIdentity`: `worker_id`, `artifact_generation`, `epoch`, `session_id`, полный `ProcessIdentity` (PID, start token, executable SHA-256).
- `EndpointArmState`: `Disarmed`, `Armed(identity)`, `Revoked(identity)`.
- `arm` разрешён только из первоначального Disarmed и проверяет срок lease.
- `rearm_for_new_session` требует строго больший epoch, новый session ID и новую ProcessIdentity.
- `disarm` сохраняет последнюю identity; повторное использование прежнего epoch запрещено.
- Opaque `TrustedWorkerIngressBinding` содержит lease deadline; просроченный token не может активировать endpoint.

## IMPLEMENTED — Linux UDS и Windows Named Pipe

Оба менеджера теперь:

- хранят полный endpoint identity рядом с активным OS endpoint;
- имеют явные `arm`, `disarm`, `revoke`, `rearm_for_new_session`;
- требуют live lease при arm/rearm;
- сверяют полный tuple с текущим Station Runtime binding перед enqueue и owner-forward;
- при первом отсутствии Active binding, истечении lease или несовпадении tuple немедленно снимают listener/pipe и переводят endpoint в Revoked до следующей сессии;
- сохраняют endpoint disarmed/revoked при отсутствии Active binding;
- повторно проверяют ProcessIdentity на уровне ОС.

Transport checks остаются платформенными:
- Linux UDS: kernel peer credentials и проверка PID/start token/executable digest;
- Windows Named Pipe: kernel client PID, impersonated SID и проверка process identity.

## IMPLEMENTED — единый Runtime owner и Host lifecycle fence

- `StationRuntimeControlClient::revoke_active_binding` добавлен как owner-thread команда. Revoke сериализуется с enqueue/publish и отзывает текущую ACTIVE session.
- Host provisioning adapter реализует `revoke_worker_binding`.
- Host Control перед Start/Stop Driver Instance вызывает Runtime revoke и endpoint disarm.
- Host Control Runtime на non-heartbeat watchdog lifecycle events вызывает тот же fence; ошибка fencing переводит Host в fail-closed shutdown.
- Fence пытается выполнить оба действия даже при ошибке Runtime revoke: endpoint disarm всё равно выполняется.
- Host `DataPlaneEndpointManager` contract теперь предусматривает `create_and_arm_endpoint(prepared, runtime_generation, binding, now)` только после `activate_binding()`, а также `disarm` и точный `revoke`. Платформенные менеджеры имеют собственные `arm/rearm_for_new_session` методы; конкретный Host adapter, который связывает их с этим trait, пока отсутствует.

## Fault-injection coverage added / retained

- DEV454: trusted batch, поставленный в очередь до revoke, помещается в quarantine с `SessionNotAdmitted`; Point Runtime не меняется.
- DEV455: EndpointArmState проверяет lease expiry, запрещает arm после revoke, требует epoch/session/process identity change.
- DEV456: Station owner отвергает stale epoch и чужой ProcessIdentity при передаче batch; owner revoke снимает Active binding, после чего старый token не проходит enqueue.
- Linux UDS: сохранён тест неверного kernel peer PID.
- Windows Named Pipe: добавлен тест неверного kernel peer PID; существующий E2E проверяет успешный transport path.

## Оставшиеся разрывы — НЕ ACCEPTED

1. Нет подтверждённого exact-HEAD Linux/Windows build/test run для этих изменений.
2. Concrete production adapter, связывающий Host `create_and_arm_endpoint/disarm/revoke` с UDS/Named Pipe managers, ещё не реализован.
3. `StartDriverInstance` всё ещё использует синхронный обычный `supervisor.start`; staged `start_deferred → READY → Prepare/Activate Binding → arm endpoint → configure/start` не завершён.
4. Host Control не должен объявлять Worker telemetry-ready, пока staged activation не активирует новый epoch и endpoint.
5. Serial lease / stop-reap / quarantine acceptance остаются отдельными gates.

## Статус

- SPECIFIED: полный tuple и state machine; epoch является runtime-generation token Supervisor.
- IMPLEMENTED: shared identity/state, UDS/Named Pipe manager fencing, owner revoke command, Host stop/start/watchdog fence, fault-injection test source.
- TESTED: **не подтверждено**. В этой сессии локальный cargo test не запускался. GitHub Actions для проверяемого PR HEAD пока не вернули workflow runs/status.
- ACCEPTED: **нет**. PR остаётся Draft; production readiness и готовность драйверов не повышались.

Следующий шаг: concrete Host endpoint-manager adapter + staged StartDriverInstance activation barrier. Host уже имеет Supervisor staged API и Runtime prepare/READY/activate owner commands, но production startup-to-arm chain пока не соединена.
