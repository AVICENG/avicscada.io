# DEV572 — Сквозная fault-injection группа A для staged Start

**Ветка:** `work/bacnet-ip-rust-runtime-dev442`  
**PR:** #145  
**Зафиксированный HEAD при подготовке журнала:** `bff69efef4cebcd8fdbc5349e11a6640c118c80d`  
**Статус:** исходники и тестовые сценарии добавлены; исполнение `cargo test` и exact-HEAD CI пока не подтверждены.

## Что добавлено

### #1 — READY timeout

Тест `staged_start_real_silent_worker_ready_timeout_reaps_and_preserves_manifest` использует собранный `avic-host-test-worker` с доверенным аргументом `--silent-before-ready`.

- Worker получает INITIALIZE, не публикует READY и остаётся доступен для STOP v1.
- Проверяется, что Supervisor остаётся в `Starting`, а `ready_process_identity()` не доступен.
- READY deadline истекает детерминированно внутри теста; staged transaction выполняет rollback.
- Проверяется `WorkerState::Stopped`, ноль вызовов PrepareBinding / endpoint create / disarm, сохранение `ProvisionedManifestState` и `Prepared` в живой таблице.
- После закрытия ledger и повторного `HostGenerationLedger::open(...)` незавершённая запись восстанавливается как fail-closed `Quarantined`.

### #3 — отказ ActivateBinding

Тест `staged_start_activate_binding_failure_uses_real_runtime_owner_and_worker` использует реальный `StationRuntimeControlService::start`, настоящий `HostStationRuntimeControlAdapter`, настоящий `WorkerSupervisor` и штатный test Worker.

- Сессионный ключ регистрируется через owner command; тестовая handshake authority формирует и проверяет Runtime proof и проверяет live ProcessIdentity.
- Injected отказ ActivateBinding запускает rollback.
- Проверяется трасса `B0:worker_ready → B:revoke_binding → B2:confirm_process_reaped`, `WorkerState::Stopped`, отсутствие ACTIVE ingress binding и отсутствие endpoint creation.
- Живая таблица возвращается в `Prepared`; повторное открытие незавершённого ledger даёт `Quarantined`.

### #4a / #4b — частичное создание настоящего endpoint

Добавлены платформенные тесты:
- Linux: `staged_start_partial_real_uds_bind_disarm_and_quarantine_matrix`.
- Windows: `staged_start_partial_real_named_pipe_bind_disarm_and_quarantine_matrix`.

Оба теста используют настоящий endpoint manager и реальный Host platform adapter. Сначала Runtime owner регистрирует Worker lane; отдельный crate-private `register_endpoint_config` устанавливает только конфигурацию OS endpoint и не создаёт второй ingress lane.

Fault wrapper вызывает реальный `create_and_arm_endpoint`, убеждается, что OS listener перешёл в `Armed`, удерживает lease в диагностическом `held_partial_lease` без вызова `cleanup()`, после чего возвращает injected error.

- **#4a:** disarm проходит; endpoint становится `Disarmed`, listener закрыт, `cleanup_calls == 0`, HostInstanceTable возвращается в `Prepared`.
- **#4b:** disarm намеренно отказывает; endpoint остаётся `Armed`, HostInstanceTable становится durable `Quarantined`; после assertions тест явно disarm-ит endpoint и освобождает диагностический lease.
- Для обеих ветвей проверяется trace: `B0:worker_ready → C1:disarm → B:revoke_binding → B2:confirm_process_reaped`.

Порядок B0 перед C1 отражает реальный поток: WorkerReady подтверждается до попытки создания endpoint; C1 происходит позже в rollback. После успешного WorkerReady Host больше не посылает дублирующий WorkerReady при компенсации. Для неоднозначного PrepareBinding timeout повторный WorkerReady остаётся допустимым, поскольку подтверждённый флаг ещё не установлен.

## Дополнительные архитектурные изменения

- В `StagedStartDriverInstance` добавлен `worker_ready_confirmed`. Это исключает лишний WorkerReady после уже подтверждённого owner ACK, не закрывая recovery-путь после неоднозначного PrepareBinding timeout.
- В UDS и Named Pipe manager добавлен crate-private `register_endpoint_config`: он устанавливает endpoint registration без повторного создания Runtime ingress lane. Доступ к данным по-прежнему требует opaque ACTIVE binding и ProcessIdentity.
- Тестовый Named Pipe путь получает SID текущего Host процесса через crate-private helper; это не выдаёт пользователю новый публичный API.
- Диагностический lease-slot удерживает реальный lease без `std::mem::forget`; тест явно закрывает OS endpoint перед освобождением слота.

## Проверки и ограничения

- Тестовые исходники #1, #3, #4a и #4b добавлены.
- Ветка содержит тесты для Linux UDS и Windows Named Pipe.
- На зафиксированном HEAD `bff69efef4cebcd8fdbc5349e11a6640c118c80d` GitHub API не вернул workflow runs и combined statuses.
- Локальный `cargo test --all-targets`, `cargo fmt -- --check` и Clippy в этой сессии не запускались: рабочий checkout репозитория в среде исполнения недоступен. Поэтому тесты пока **не считаются пройденными**, а Группа A не получает статус ACCEPTED до exact-HEAD Linux + Windows CI.
- BACnet/IP и Modbus TCP readiness не повышаются на основании добавления тестового исходника.

## Следующий gate

1. Получить exact-HEAD Linux + Windows Rust CI.
2. Исправить все compile / rustfmt / Clippy failures без ослабления lifecycle assertions.
3. Подтвердить все четыре сценария на точном HEAD.
4. После этого переходить к Группе B/V (#5–#8).
