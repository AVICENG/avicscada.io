# DEV451 — Единый владелец Station Runtime Worker Ingress

Статус: DESIGN / NOT IMPLEMENTED / NOT ACCEPTED  
Область: BACnet/IP и Modbus TCP; не зависит от SNMP, MQTT или KNX.

## 1. Проверенное состояние исходников

На ветке `work/bacnet-ip-rust-runtime-dev442` подтверждены следующие интерфейсы:

- `StationRuntimeControlService` передаёт единственное владение `StationRuntime` выделенному owner thread. Клиент принимает control frames и регистрацию session key, но пока не предоставляет операции Worker provisioning и telemetry ingress.
- `WorkerUdsEndpointManager::register_worker` требует `DriverAdmissionApproval`, `WorkerIngressHub`, source ID и point allowlist.
- `WorkerUdsEndpointManager::reconcile_from_runtime` требует прямой доступ к Runtime snapshot и сверяет OS process identity, PID и Generation.
- `WorkerUdsEndpointManager::receive_and_enqueue` требует одновременно mutable endpoint manager, ingress hub и mutable StationRuntime.
- `PreparedWorkerInstance::inject_data_plane_provisioning` уже валидирует protocol-specific point manifest и возвращает точные point IDs. Это единственный источник allowlist; второй независимый список создавать нельзя.
- `HostControlOperation::StartDriverInstance` сейчас запускает Worker, ждёт RUNNING и переводит HostInstanceTable в ACTIVE. Он не выполняет Station Runtime authenticated binding, ingress registration, descriptor injection или endpoint reconciliation.
- `DriverAdmissionEvidence` имеет закрытые поля. Production evidence factory отсутствует; полный helper доступен только под `cfg(test)`.

## 2. Архитектурное решение

Не добавлять второй владелец Runtime и не передавать `&mut StationRuntime` между потоками.

Единый Station Runtime owner должен владеть совместно:

1. `StationRuntime`;
2. `WorkerIngressHub`;
3. `WorkerUdsEndpointManager` на Linux либо эквивалентным Windows Named Pipe endpoint manager;
4. admission authority и журналом доказательств admission;
5. общей `StationMonotonicClock`.

Host Control owner остаётся отдельным и единственным владельцем `WorkerSupervisor`. Между ними действует bounded request/reply control contract. Runtime owner не запускает процессы; Supervisor не принимает и не пересылает hot telemetry.

Transport accept/read/write может выполняться ограниченным числом endpoint I/O threads. Эти потоки не получают mutable Runtime state. Они передают ограниченные события в Station Runtime owner queue. Только owner thread изменяет Runtime, ingress hub, endpoint registrations, leases и admission state.

## 3. Нормативный phased start

Для одного DriverInstance и одного Artifact Generation:

1. Host проверяет доверенный Registry profile и durable Prepared registration.
2. Host извлекает единый point manifest из Prepared Artifact. Manifest digest, Worker ID, Station ID, DriverInstance ID и Artifact Generation связываются в одной provisioning record.
3. Host инициирует authenticated control binding с Station Runtime: descriptor, session, epoch, capability digest и lease.
4. Supervisor запускает Worker и выполняет READY/identity handshake. Supervisor сообщает Host фактическую OS process identity и runtime Worker generation.
5. Host передаёт Runtime owner подписанное/аутентифицированное lifecycle evidence о конкретном Worker process. Runtime проверяет соответствие ожидаемому descriptor и generation.
6. Runtime активирует binding только после проверки session authentication, Worker READY и exact process identity.
7. Admission authority собирает доказательства из владельцев подсистем и проверяет каждое доказательство по Worker ID, profile digest, Artifact ID/Generation и process identity.
8. Admission authority выдаёт opaque approval только при наличии всех обязательных доказательств. Вызывающий код не может передать набор boolean или самостоятельно создать approval.
9. Runtime owner регистрирует ingress lane с point IDs, возвращёнными `inject_data_plane_provisioning`, и создаёт endpoint для точной PID/UID/GID либо Windows process SID identity.
10. Host получает descriptor от endpoint manager и добавляет его в configure payload Prepared Worker. Повторное изменение manifest после admission запрещено.
11. Supervisor выполняет configure и start. Только подтверждённый RUNNING завершает старт. HostInstanceTable переводится в ACTIVE после успешной Runtime provisioning и Worker RUNNING.
12. C Worker публикует telemetry напрямую в Station Runtime ingress. Supervisor остаётся вне telemetry path.

Любой сбой до завершения последовательности: endpoint закрывается, lease отзывается, lane деактивируется, Worker останавливается через Supervisor. Если STOP ACK/EOF/reap не доказаны, Host instance и Runtime binding переводятся в Quarantined; повторный запуск запрещён до fencing.

## 4. Production admission evidence — источники, не флаги

| Проверка | Источник доказательства |
|---|---|
| registry_binding | immutable trusted Worker Registry entry + verified profile digest |
| os_authenticated_channel | OS peer credentials / named-pipe client identity + authenticated control session |
| resource_isolation | подтверждение платформенного process containment policy |
| fairness_verified | конфигурация и runtime counters bounded per-worker ingress scheduling |
| fault_isolation_verified | действующие lane quotas, queue overflow isolation и quarantine policy |
| sequence_generation_verified | активный Runtime binding, monotonic sequence tracker и exact Generation |
| quality_mapping_verified | установленная версия quality policy и protocol value mapping profile |
| exclusive_lifecycle_verified | Supervisor owner token, exact process identity и durable Host generation ledger |
| observability_verified | активные bounded lifecycle/ingress counters и audit event sink |
| ci_acceptance_passed | trusted build/test attestation, привязанная к worker artifact digest и target matrix |

Наличие файла workflow, локального теста или caller-supplied boolean не является CI attestation. Пока CI attestation verifier и перечисленные subsystem proof APIs не реализованы, production approval не выдаётся и ingress остаётся fail-closed.

## 5. Обязательные API/модули для реализации

- Расширить командный протокол Station Runtime owner bounded-командами PrepareBinding, RecordWorkerReady, ActivateBinding, AdmitWorkerIngress, DeactivateWorkerIngress, ReconcileEndpoint и DrainTelemetry.
- Команды должны быть идемпотентны по request ID и scoped по Station/Artifact/Worker/Generation.
- Создать единую provisioning record, которая хранит manifest digest, allowlist, process identity, lease/epoch, endpoint descriptor state и admission proof references.
- Перенести mutable `WorkerIngressHub` и endpoint manager под Runtime owner. Не создавать второй `StationRuntime` или второй независимый mutable registry.
- Host Control должен иметь явный phased Supervisor start API: spawn/READY identity → pre-configure provisioning callback → configure → start/RUNNING. Callback не должен иметь доступа к mutable Supervisor или process handles.
- Endpoint manager должен получать только opaque approval, созданный Runtime admission authority, и один point manifest.
- Windows Named Pipe реализация должна иметь ту же state machine и exact process identity semantics, что Linux UDS.
- Stop/restart path должен отзывать binding и endpoint до повторного использования Worker ID; stale generation и PID reuse должны fail closed.

## 6. Приёмочные тесты

Минимальные отрицательные сценарии:

- Runtime control session отсутствует/не аутентифицирована;
- READY process identity отличается от OS process identity;
- неверный Worker ID, Station ID, Artifact ID, profile digest или Generation;
- просроченный/revoked lease;
- подмена или расширение point allowlist;
- повторная регистрация endpoint и конфликт Worker ID;
- Worker restart с тем же ID, но новым PID/Generation;
- PID reuse / stale endpoint;
- queue saturation и endpoint disconnect;
- descriptor injected до admission либо после manifest mutation;
- configure/start отказ после endpoint registration;
- STOP ACK missing, EOF missing, process reap timeout;
- Runtime owner shutdown во время provision/reconcile/telemetry.

Каждый сценарий должен проверяться на Linux UDS и Windows Named Pipe. Cross-language golden vectors и реальный BACnet/IP C Worker должны подтвердить end-to-end публикацию. Затем тот же provisioning contract проверяется на Modbus TCP.

## 7. Запреты

- Не делать поля `DriverAdmissionEvidence` публичными.
- Не добавлять production helper, который просто устанавливает десять boolean в true.
- Не использовать `test_complete_evidence()` вне тестов.
- Не переводить HostInstanceTable в ACTIVE только по факту Worker RUNNING.
- Не считать endpoint registration или descriptor generation доказательством telemetry publication.
- Не передавать telemetry через Supervisor или Python.
- Не ждать SNMP/MQTT/KNX для приёмки BACnet/IP и Modbus TCP.
- Не менять readiness percentage до реализации и exact-HEAD CI/fault-injection подтверждений.

## 8. Текущий статус

Этот документ фиксирует проверенную границу и целевой контракт. Он не является реализацией и не закрывает ни один production acceptance gate. BACnet/IP и Modbus TCP readiness не повышается.
