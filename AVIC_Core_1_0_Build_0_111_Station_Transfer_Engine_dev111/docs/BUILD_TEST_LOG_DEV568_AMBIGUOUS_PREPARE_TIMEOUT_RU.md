# DEV568 — неоднозначный PrepareBinding timeout в полном staged Start

## Цель

Проверить реальный таймаут ответа PrepareBinding после получения аутентифицированного READY от avic-host-test-worker, когда команда уже помещена в очередь живого StationRuntimeControlService, но owner thread удерживается тестовым барьером.

## Реализация

- HostStationRuntimeControlAdapter::prepare_binding теперь различает StationDataPlaneError::Timeout и прочие ошибки. Timeout означает, что bounded RPC не получил ответ после enqueue; Host не трактует его как доказанный отказ Runtime.
- StagedStartDriverInstance фиксирует binding_prepare_uncertain при таком timeout.
- Полный rollback сохраняет обязательный порядок: попытка WorkerReady для точной ProcessIdentity → RevokeBinding → Supervisor STOP v1 / EOF / OS reap → Runtime ConfirmProcessReaped.
- Даже если поздняя компенсация завершится успешно, неоднозначный Prepare timeout не возвращает Host Instance в Prepared: текущая Host generation переводится в durable Quarantined.
- Для диагностики добавлен отдельный ответ driver_instance_runtime_binding_prepare_timeout_quarantined.
- Тестовый owner barrier открыт только под cfg(test) и не расширяет production API.

## DEV568 fault-injection test

Добавлен dev568_ambiguous_prepare_timeout_quarantines_full_host_start_with_live_runtime_owner в rust/avic-system-runtime/src/host_control_staged_start_fault_injection.rs.

Сценарий:
1. Поднимается реальный StationRuntime и единственный StationRuntimeControlService.
2. Provision выполняется через реальный HostStationRuntimeControlAdapter; lane регистрируется через owner admission.
3. HostPlatformEndpointAdapter создаётся с монотонными часами того же Runtime owner.
4. Реальный avic-host-test-worker запускается без --silent-before-ready и проходит authenticated READY.
5. Вызов prepare_binding удерживает owner thread после enqueue; 2 ms reply deadline истекает.
6. Полный StagedStartDriverInstance::advance() запускает rollback, пока owner всё ещё удерживается. Компенсационные owner RPC также не получают ответа в пределах deadline; Supervisor выполняет STOP и OS reap.
7. Проверяются Quarantined, отсутствие active_session и endpoint descriptor, отсутствие вызова activate_binding, отсутствие создания/commit endpoint.
8. После возврата Host transaction owner освобождается и обрабатывает поздние Prepare → WorkerReady → Revoke. Отдельный ConfirmProcessReaped использует сохранённую точную ProcessIdentity.
9. Поздняя очистка Runtime не понижает Host quarantine; cold reopen Generation Ledger сохраняет Quarantined.

## Архитектурные ограничения

- Нет mock Runtime owner и нет подмены prepare_binding результатом заранее созданной ошибки.
- Test-only barrier не меняет production lifecycle API.
- Timeout не считается доказательством отсутствия binding.
- activate_binding и endpoint activation не должны выполняться после неоднозначного Prepare timeout.
- Quarantine не снимается поздней очисткой Runtime; повторный Start не разрешается автоматически.

## Состав изменений

- rust/avic-system-runtime/src/host_control.rs
- rust/avic-system-runtime/src/station_control_service.rs
- rust/avic-system-runtime/src/host_control_staged_start_fault_injection.rs

## Проверки и статус

- Тестовый исходник добавлен.
- В этой сессии локальные cargo fmt, cargo test, Windows build и Linux build не выполнялись.
- На момент подготовки записи GitHub Actions для exact HEAD ещё не опубликованы; CI PASS не заявляется.
- DEV568 считается реализованным в исходниках, но не принятым до exact-HEAD CI.
