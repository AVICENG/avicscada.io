# DEV575 — Production Worker Provisioning: gap audit and closure plan

**Дата:** 2026-12-04  
**Статус:** обязательный implementation gate; production provisioning NOT ACCEPTED  
**Проверенная база:** PR #150, commit `b952270951c440638d3a3076cbc771d40e3f3e20`  
**Область:** Rust Runtime Host, Rust Station Runtime, C Workers, Station Artifact, Data Plane, Windows/Linux

## 1. Итог аудита

Базовые механизмы уже существуют в Rust: staged DriverInstance transaction, trusted manifest resolver, admission gate, mutual session handshake contracts, Station Runtime owner queue, per-Worker bounded ingress, UDS/Named Pipe Worker Data Plane endpoint managers, generation ledger, rollback/fencing и lifecycle owner thread.

Однако это пока **не замкнутая production-композиция**.

Проверенный executable:
`AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/rust/avic-system-runtime/src/bin/avic-runtime-host.rs`

Фактическое поведение:
- вызывает `HostControlRuntime::start_production(...)`;
- не создаёт `HostControlProvisioningDeps`;
- выводит `driver_instance_provisioning=disabled`;
- предоставляет Host Control transport, но не запускает полноценный production DriverInstance provisioning/start.

Библиотека содержит `HostControlRuntime::start_production_with_provisioning(...)`, но само наличие API не означает, что оно подключено к реальным trust, session, Runtime и endpoint services.

## 2. Что уже реализовано (не переоценивать)

| Подсистема | Реализация в исходниках | Production acceptance |
|---|---|---|
| Rust Supervisor owner thread и bounded Host Control queue | Есть | CI проходит; production provisioning отдельно |
| Staged DriverInstance transaction и compensation | Есть | Нужен положительный E2E |
| Signed Station Artifact resolver | Есть; Unix descriptor-relative path | Windows resolver остаётся fail-closed |
| Driver admission contract | Есть; десять evidence gates | Нет подтверждённой production authority |
| Session handshake protocol и validation | Есть | Нет подтверждённой production Host authority и credential provider |
| Station Runtime control owner/client | Есть как библиотечный сервис | Не подтверждён единый production process composition с Host |
| Worker UDS / Named Pipe endpoint adapters | Есть платформенные основы | Нет подтверждённого сквозного production wiring |
| C Worker Data Plane ingress | Есть bounded lanes, session/generation/sequence checks | Нужен положительный real-worker telemetry E2E |
| SecretStore | Есть в Python migration code | Не является Rust production credential provider |

## 3. Блокирующие пробелы

### G1. Production Station Runtime process/composition root
Нужен Rust-owned процесс или однозначно определённая композиция Station Runtime, которая:
- создаёт единственный `StationRuntime` и `WorkerIngressHub` owner;
- запускает bounded `StationRuntimeControlService`;
- поднимает платформенный Station Control endpoint;
- предоставляет Host только `StationRuntimeControlClient` adapter;
- держит один monotonic clock для leases, freshness и endpoint admission;
- корректно останавливает endpoint threads и owner queue;
- не передаёт hot telemetry через Supervisor.

Host и Station Runtime могут быть отдельными процессами или явно утверждёнными ролями одного процесса, но границы владения, OS identities и endpoint transport должны быть реальными и проверяемыми. Не допускается скрытый in-process test adapter в production.

### G2. Trusted credential provider и SessionHandshakeAuthority
Реализовать Rust provider, который:
- получает секреты из service-owned SecretStore / защищённого OS secret handoff;
- разрешает только заранее provisioned key IDs;
- проверяет полный tuple Station/Worker/DriverInstance/Artifact/Generation/Epoch/Session/control revision;
- привязывает credentials к фактическому OS process identity и защищённому каналу;
- не читает ключи из argv, environment, обычного JSON/config или пользовательского Host Control запроса;
- zeroize-ит секретный материал и исключает его из логов/диагностики.

Нужны реальные взаимные Hello/Challenge/Finish/Confirm тесты между двумя production endpoint implementations на Linux и Windows. Test-only credentials не могут использоваться для запуска production binary.

### G3. Production DriverAdmissionAuthority
Реализовать authority, который получает evidence только из доверенных источников:
- подписанный/доверенный Worker Registry и точная binary identity/hash;
- protocol profile и capabilities конкретного Worker;
- OS authenticated endpoint и containment policy;
- lifecycle exclusivity, restart/fencing, sequence/generation, quality mapping;
- результаты обязательных platform/protocol acceptance workflows для конкретного release.

Не добавлять public constructor, который позволяет вызывающему коду выставить все десять evidence flags в true. Отсутствие любого обязательного evidence должно запрещать admission.

### G4. Production TrustedManifestResolver и Windows artifact trust
- Unix resolver сохраняет descriptor-relative no-follow bounded reads.
- Windows resolver должен получить эквивалентную HANDLE-relative проверку, DACL/owner validation, запрет reparse traversal и TOCTOU, bounded reads, digest/signature/key trust validation.
- Trust root и trusted key IDs задаются защищённой конфигурацией службы, не IPC.
- Подмена manifest, generation, protocol, scope или point bindings должна приводить к отказу до создания Worker или Runtime lane.

### G5. Реальные UDS / Named Pipe Data Plane endpoint managers
Подключить lifecycle managers к production Host owner:
- endpoint создаётся только после активной Runtime binding;
- проверяются OS PID/UID/GID либо PID/SID, Worker ID, Artifact Generation, Runtime Epoch, Session ID и lease;
- endpoint закрывается до stop/restart;
- binding отзывается до остановки процесса;
- lease сохраняется до подтверждённого cleanup и process reap;
- stale session, повтор epoch, неверный peer и просроченный lease отклоняются;
- Manager commit — только после успешной durable attach и без скрытого fallible I/O.

### G6. Runtime Host executable и безопасная конфигурация
Заменять `start_production` на provisioning composition только после реализации G1–G5. Startup должен fail closed, если отсутствует хотя бы один dependency. Не добавлять флаг, который включает provisioning с тестовыми/default credentials. Сообщение о readiness должно подтверждать фактическую готовность Runtime, authorities и endpoint managers, а не только Host Control listener.

## 4. Правильный порядок внедрения

1. **Runtime composition:** сначала Station Runtime owner + platform Station Control server + общие clock/identity/shutdown contracts.
2. **Credential/session:** Rust SecretStore provider, credential rotation/revocation, mutual handshake, replay protection.
3. **Manifest trust:** Linux acceptance сохранить; Windows HANDLE-based resolver реализовать до включения Windows production provisioning.
4. **Admission:** release-evidence-backed DriverAdmissionAuthority; запрет тестовых evidence в production.
5. **Endpoint managers:** production UDS и Named Pipe managers с явным lease ownership и revoke/disarm/rearm.
6. **Host composition:** собрать HostControlProvisioningDeps только внутри service startup, затем подключить `start_production_with_provisioning`.
7. **Positive E2E:** BACnet/IP и Modbus TCP; далее Modbus RTU; проверить point publication в Station Runtime, затем command path отдельно.
8. **Fault/recovery:** injection на каждом шаге stage/prepare/READY/handshake/binding/endpoint/commit/stop/reap; подтвердить rollback или durable quarantine.
9. **Platform acceptance:** одинаковые positive/negative suites на Windows и Linux; затем hardware acceptance и soak.

## 5. Обязательные E2E критерии

Для каждого протокола и каждой платформы тест должен запускать настоящий собранный C Worker под Rust Supervisor, а не имитировать ответы Supervisor внутренними тестовыми вызовами.

Положительный путь:
1. Проверить подписанный Station Artifact и Worker manifest.
2. Проверить Worker Registry, executable hash, scope и admission evidence.
3. Stage DriverInstance с Artifact ID/Generation.
4. Rust Supervisor запускает Worker в deferred mode.
5. Worker READY привязывается к фактическому OS ProcessIdentity.
6. Supervisor и Station Runtime завершают взаимную аутентификацию.
7. Station Runtime регистрирует lane, подготавливает и активирует binding.
8. Host создаёт endpoint с kernel-authenticated peer policy и lease.
9. Worker получает CONFIGURE/START и подтверждает RUNNING.
10. Реальная протокольная телеметрия проходит Worker → Data Plane → Station Runtime → canonical Point/Signal Runtime.
11. Проверяются quality, source, timestamp, sequence, Artifact Generation и freshness.
12. Остановка: revoke binding → disarm endpoint → STOP → OS process tree reap → confirm reaped → release lease.

Отдельный command E2E:
- разрешённая команда проходит Rust Command Gateway / OWN / LEASE / ARB / VALID;
- Worker отправляет протокольную команду;
- ACK/NACK фиксируется отдельно от физического readback;
- readback возвращается через telemetry Data Plane;
- expired lease, wrong owner, stale epoch/generation, interlock и unauthorized principal отклоняются.

Fault injection обязателен на каждом переходе. Неопределённый результат cleanup/reap означает durable quarantine, а не автоматическое объявление STOPPED.

## 6. CI и фактический статус на проверенной базе

На commit `b952270951c440638d3a3076cbc771d40e3f3e20`:
- Rust Supervisor CI: Linux PASS; Windows formatting, tests и Clippy PASS.
- Architecture Gate: PASS.
- Worker Data Plane SDK CI: PASS.
- Modbus C Workers: Linux CTest PASS; Windows build и CTest PASS; последующие Rust provisioning rollback / fail-closed checks требуют отдельного завершённого статуса.
- BACnet/IP: Linux build, codec tests и fail-closed IPC negative acceptance PASS; Rust Supervisor integration/simulator acceptance ещё выполнялись; Windows build/integration ещё выполнялись.
- AVIC Core CI был pending на момент снимка.

Это CI evidence, не production acceptance. Статусы нужно обновлять по exact PR head и не переносить PASS с предыдущего commit.

## 7. Запреты

- Не включать production provisioning с mock/test authorities, статическими тестовыми секретами или фиктивным CI evidence.
- Не ослаблять fail-closed admission, process identity, generation/epoch fencing, lease validation или endpoint revocation.
- Не запускать протокольный I/O из Python и не делать Supervisor telemetry proxy.
- Не принимать Worker как RUNNING только по READY; необходимы CONFIGURE/START и подтверждённый RUNNING.
- Не считать CMake build/CTest/codec tests эквивалентом Station Runtime E2E.
- Не объявлять промышленную готовность до Windows + Linux positive/negative E2E, fault injection, hardware acceptance и soak.

## 9. Дополнительный блокер DEV576 — динамическая регистрация Worker Data Plane endpoint

При повторной трассировке production provisioning transaction и платформенных endpoint managers обнаружен отдельный незакрытый стык G5.

### Подтверждённое состояние кода

1. Provisioning transaction в `host_control.rs` после проверки manifest/admission вызывает `runtime_client.register_worker_lane(...)`, затем сохраняет manifest в HostInstanceTable.
2. Linux `WorkerUdsEndpointManager` содержит `register_endpoint_config(...)` и `register_worker_with_owner(...)`.
3. Windows `WorkerNamedPipeEndpointManager` содержит аналогичные методы регистрации endpoint config и owner lane.
4. Production Host transaction не вызывает `register_endpoint_config` ни для одной платформы.
5. `create_and_arm_endpoint` требует уже зарегистрированную конфигурацию Worker. Следовательно, одного Runtime lane registration недостаточно для реального создания endpoint.
6. Owner-registration helper нельзя просто вызвать дополнительно после Host `register_worker_lane`: helper сам регистрирует lane в Station Runtime, что создаст повторную регистрацию/ошибку.
7. Для Linux endpoint path, owner и peer PID/UID/GID должны происходить из service-pinned runtime layout и фактического OS process identity.
8. Для Windows Named Pipe registration требует host SID и worker SID. Production источник/проверка worker SID и его связь с реальным process token должны быть частью доверенной process containment policy. Подставлять host SID без подтверждённой модели Worker token нельзя.

### Требуемое исправление

- Разделить endpoint manager API на две явные операции: атомарная регистрация уже допущенного Runtime lane endpoint config и последующая активация endpoint после READY/handshake/BindingActive.
- Endpoint config registration должен быть вызван ровно один раз после успешного `register_worker_lane` и до staged START; rollback обязан удалить config и Runtime lane в обратном порядке.
- При отказе регистрации endpoint config Worker не должен перейти в CONFIGURE/START; Host обязан выполнить подтверждённый rollback/reap или durable quarantine.
- Linux: генерировать endpoint path из service-owned runtime directory + проверенного Worker ID/идентификатора поколения; проверять длину Unix socket path, каталог, права, владельца и peer credentials.
- Windows: вычислять/проверять фактический Worker token SID после создания процесса в containment job; Named Pipe ACL и client SID/PID должны быть привязаны к этому токену. Если Worker identity не подтверждена — admission/start fail closed.
- Не использовать второй вызов `register_worker_with_owner`, не дублировать Runtime lane registration и не открывать endpoint до ACTIVE binding.
- Добавить fault injection на config registration, endpoint bind, rollback unregister и SID/token mismatch на Linux и Windows.

### Обновлённый статус

- **G5 не закрыт:** платформенные endpoint manager механизмы существуют, но production динамическая регистрация endpoint config не включена в Host provisioning transaction.
- **Новый блокер G7:** единый lifecycle registration/configuration для Worker endpoint + подтверждение OS identity для Named Pipe/UDS.
- До реализации G7 положительный Worker → Station Runtime Data Plane E2E невозможен; endpoint activation нельзя считать production-ready.

## 8. Статус

- **SPECIFIED:** архитектура lifecycle, trust, handshake, Data Plane и staged rollback.
- **IMPLEMENTED:** существенные библиотечные механизмы и CI fixtures.
- **TESTED:** отдельные Linux/Windows CI компоненты; полный production positive E2E не закрыт.
- **ACCEPTED:** **NO** — G1–G6 и обязательные E2E criteria остаются блокирующими.

Этот документ является обязательным gate для включения DriverInstance provisioning в production Runtime Host.

## 10. DEV577 — Точная точка интеграции G7 в Host Control

Повторная трассировка production кода уточнила, где должен выполняться G7. Это не операция в provision_ready(): к этому моменту Worker уже запущен deferred и прошёл READY/handshake. Endpoint config должен быть подготовлен раньше, в Host-owned provisioning transaction, но endpoint listener должен оставаться disarmed до ACTIVE Runtime binding.

### Текущая последовательность в коде

- HostControlOperation::ProvisionDriverInstance вызывает provision_driver_instance_transaction(...).
- StagedStartDriverInstance::begin(...) выполняет admission и deferred process spawn.
- provision_ready(...) выполняет READY identity check, handshake, Runtime prepare/ready/activate, затем вызывает endpoint manager create_and_arm_endpoint(...).
- Платформенные endpoint managers требуют заранее установленную immutable registration config.
- В Linux/Windows integration tests эта конфигурация регистрируется вручную после provision(...) и до StagedStartDriverInstance::begin(...). Production dispatcher такого шага не делает.

### Требуемый API-контракт

Добавить в Host-owned provisioning dependency явную операцию предварительной регистрации, не смешивая её с Runtime lane registration:

    prepare_endpoint_config(prepared_instance, signed_manifest, service_endpoint_policy) -> EndpointConfigLease

Требования:
- Вызывать после deferred spawn, получения READY и измерения Host-ом фактического ProcessIdentity, но до prepare_binding / activate_binding и до открытия endpoint listener. Так Windows SID можно получить из токена именно созданного Worker, а Linux peer identity сопоставить с точным PID/start token.
- Принимать endpoint policy только из service-pinned Host configuration, никогда из Host Control IPC payload.
- Источник source_id и point allowlist брать из уже проверенного Station Artifact; не принимать второй независимый список.
- Linux: path строить внутри service-owned runtime directory; до spawn проверять каталог, owner/mode, path length, отсутствие symlink/reparse; rollback удаляет только конфигурацию, принадлежащую этому transaction ID.
- Windows: pipe name строго выводить из Worker ID; host SID проверять по текущему service token; worker SID связывать с фактическим token запущенного Worker. Если Supervisor запускает Worker под тем же service token, это должно быть доказано через retained process token/identity и закреплено тестом. Если запуск под отдельным token — SID берётся из фактически назначенного token, а не из конфигурации Core.
- Lease конфигурации должна быть move-only/RAII либо иметь явный idempotent rollback; commit только после durable provisioning state.
- Повторная Provision с тем же Artifact ID/Generation должна быть idempotent; другая конфигурация для существующего Worker ID — conflict.
- Не открывать listener и не принимать telemetry на этапе config registration.

### Обязательный порядок операций

**Provision transaction:**
1. Resolve и verify подписанный manifest.
2. Проверить protocol profile, artifact generation, worker executable identity и admission evidence.
3. Зарегистрировать Worker lane в Station Runtime ровно один раз.
4. Сохранить provisioned manifest, включая подписанный source_id, point allowlist и artifact digest; при ошибке persistence unregister lane, иначе quarantine.

**Staged Start transaction:**
5. Deferred spawn и ожидание READY.
6. Измерить и проверить фактический OS ProcessIdentity (PID + start token + executable digest).
7. Подготовить disarmed endpoint config lease из сохранённого source_id и service-pinned endpoint policy; Windows worker SID получить из фактического process token, Linux socket path вывести из service-owned runtime directory.
8. Выполнить mutual handshake, Runtime prepare/ready/activate; до ACTIVE binding listener не открывать.
9. После ACTIVE binding выполнить create_and_arm_endpoint, descriptor injection, CONFIGURE/START и подтвердить RUNNING.
10. При любой ошибке после config preparation — revoke binding, disarm/revoke endpoint, STOP/reap, release config, unregister lane по согласованному rollback контракту; неопределённый cleanup означает durable quarantine.

### Почему нельзя добавить простой вызов в текущий provision_ready()

Сам provision_ready() — правильная транзакционная точка, но только после того, как Host получил READY и измерил ProcessIdentity, и до Runtime binding activation. До spawn Windows Worker token ещё не существует, поэтому SID нельзя достоверно зафиксировать раньше. Нельзя откладывать регистрацию и до create_and_arm_endpoint: к этому моменту binding уже ACTIVE, а отсутствие заранее подготовленной конфигурации создаёт окно частично активированного запуска. Provisioned-but-not-started instances при этом сохраняют только Runtime lane и подписанный manifest; endpoint config появляется на конкретный process incarnation и снимается при rollback/Stop.

### Приёмочные тесты DEV577

- Provision без endpoint policy — отказ до Worker spawn.
- Endpoint config register failure — Runtime lane не остаётся зарегистрированным.
- Runtime lane registration failure — endpoint config lease откатывается.
- Durable state write failure — оба ресурса компенсируются или Instance переходит в durable quarantine.
- Duplicate provision same generation — idempotent, без второго lane/config.
- Duplicate Worker ID with different generation/config — fail closed.
- Worker READY before binding ACTIVE — endpoint listener не принимает подключения.
- ACTIVE binding — endpoint активируется ровно один раз.
- Linux peer PID/UID/GID mismatch и Windows PID/SID/token mismatch — соединение отклонено.
- Stop/restart — endpoint disarmed/revoked до process stop; stale epoch не может повторно активироваться.
- Весь набор выполняется на Linux и Windows с настоящим Rust owner и платформенным endpoint manager.

**Статус G7:** точка интеграции определена; реализация в production dispatcher отсутствует; acceptance NOT PASSED.


## 11. DEV578 — G7 endpoint-config registration: source integration confirmed

**Проверенная база кода:** PR #150, HEAD `fc0513900f092c87255b7370cc5964048d1c1881`.

Уточнён статус G7: необходимый production call path уже реализован в библиотечном staged-start transaction. Прежнее описание «production dispatcher такого шага не делает» относится к более раннему снимку и не должно переноситься на текущий source.

Подтверждённая последовательность:
1. `StagedStartDriverInstance::provision_ready()` получает измеренный `ProcessIdentity` от Supervisor и проверяет его.
2. До mutual handshake и Runtime binding activation выставляет `endpoint_config_prepare_attempted` и вызывает `DataPlaneEndpointManager::prepare_endpoint_config(worker_id, signed source_id, process_identity)`.
3. Linux UDS adapter проверяет process identity, получает endpoint path только из service-owned runtime directory и регистрирует immutable config в `WorkerUdsEndpointManager`.
4. Windows Named Pipe adapter извлекает Worker SID из фактического process token через `process_user_sid(process_identity)`, проверяет Host SID и регистрирует config с derived pipe name.
5. Listener остаётся disarmed; `create_and_arm_endpoint()` вызывается только после Runtime ACTIVE binding.
6. Rollback освобождает endpoint config, если preparation была начата; неуспешная компенсация участвует в quarantine gate.

### Исправление тестовой фикстуры

Linux fault-injection test ранее вручную вызывал `register_endpoint_config()` до staged start. Это дублировало реальный lifecycle-вызов из `prepare_endpoint_config()` и останавливало сценарий до проверки rollback после частичного bind.

В DEV578 ручная предварительная регистрация удалена. Тест только вычисляет ожидаемый socket path для assertions; регистрацию выполняет сам staged lifecycle. Это соответствует production ownership и сохраняет проверку partial bind → disarm/revoke → process reap → config cleanup/quarantine.

### Подтверждённые результаты и ограничения

- Linux Modbus TCP/RTU CI на HEAD `c399e18a4fd5baead60dc8f0ed91c3df1dc200df`: compiled CTest PASS; Host provisioning rollback fault-injection PASS; Modbus TCP fail-closed check PASS.
- Новый C PTY test проверяет inherited RTU descriptor на реальном request/response обмене, а не только открытие устройства.
- На HEAD `fc0513900f092c87255b7370cc5964048d1c1881` повторный exact-head CI ожидает завершения; результаты предыдущего commit не переносятся автоматически.
- G7 source integration: **IMPLEMENTED**.
- G7 Linux lifecycle regression: **TESTED / PASS на указанном HEAD**.
- G7 Windows Named Pipe lifecycle regression: **PENDING exact-head Windows CI**.
- G7 production acceptance в составе реального production Host composition: **NOT ACCEPTED**, пока G1–G6 не закрыты.

**Следующий блокирующий приоритет не G7, а G1–G3:** production Station Runtime composition root, Rust credential provider/SessionHandshakeAuthority и release-evidence-backed DriverAdmissionAuthority. Нельзя включать `start_production_with_provisioning` с test/mock authorities.


## 12. DEV579 — Signed Driver Admission Authority

В Rust System Runtime добавлен SignedDriverAdmissionAuthority.

### Контракт подписанного release evidence catalog
- Ed25519 подпись проверяется относительно service-pinned key_id и public key, переданных доверенным startup composition.
- Payload — строгая типизированная JSON-схема v1; неизвестные и повторяющиеся поля отклоняются.
- Каталог ограничен 1 MiB и 256 Worker entries; проверяются release ID, issued/expiry timestamps, source commit и CI run ID.
- Каждая запись привязана к точным Worker ID, profile ID, protocol и executable SHA-256.
- Все 10 admission evidence claims должны быть true; иначе authority не создаёт approval.
- Approval повторно проверяет expiry и scope. Worker другого профиля, протокола или бинарного хеша не получает admission.
- Каталог подписывает release publisher; ci_run_id и source_commit входят в подписанный payload. Неподписанный JSON/флаг CI не является доказательством.

### Тесты, добавленные к authority
- valid signature + exact Worker/profile/protocol/binary match;
- Worker ID, protocol и executable digest mismatch;
- payload tampering;
- signed but incomplete evidence;
- untrusted signing key ID.

### Статус DEV579
- SPECIFIED: signed catalog contract.
- IMPLEMENTED: Ed25519 verification, strict schema, expiry, scope-bound admission, fail-closed checks.
- TESTED: новые тесты добавлены, но exact-HEAD Windows/Linux CI ещё queued; PASS не заявляется.
- ACCEPTED: NO — authority пока не подключена к production Host root. Нужны service-owned catalog loading с платформенной защитой, production SecretStore/credential provider, live process identity binding и positive Worker → Station Runtime E2E.

Важно: конструктор authority принимает bytes и pinned key от доверенного startup caller. Он намеренно не открывает произвольный путь и не принимает ключ из Host Control IPC. До появления защищённого Windows/Linux catalog loader нельзя включать его в production composition.


## 13. DEV580 — READY process image must match admitted binary digest

Проверка DEV579 выявила важный разрыв между admission и реальным процессом: release catalog и Worker Registry связывали approval с ожидаемым SHA-256, но общий Host-side handshake gate до этой правки проверял у ProcessIdentity только PID/start token и формат digest. Сам факт, что Supervisor измерил hash живого процесса, ещё не означал, что он совпал с admission-approved образом.

Исправлено в `attest_ready_session_checked()`: до вызова любой `SessionHandshakeAuthority`, до подготовки Runtime binding и до активации endpoint Host сравнивает `ProcessIdentity.executable_sha256`, измеренный через сохранённый OS process handle, с `PreparedWorkerInstance.spec.expected_executable_sha256`. Сравнение hex case-insensitive; неверный формат или несовпадение завершается fail-closed кодом `handshake_worker_executable_digest_mismatch`.

Добавлены регрессионные тесты:
- одинаковый digest в разном регистре принимается;
- другой измеренный binary digest отклоняется;
- malformed expected digest отклоняется.

Это общий неизменяемый Host gate, поэтому тестовая или будущая production реализация `SessionHandshakeAuthority` не может обойти проверку бинарной идентичности.

**Статус:** IMPLEMENTED; новые Linux/Windows exact-HEAD CI результаты ожидаются. Не объявлять production acceptance до прохождения обоих target OS и полного E2E.


## 14. DEV581 — Pinned Station Control Credential Provider

Добавлен общий policy-enforcing слой `PinnedStationControlCredentialProvider` между Station Control UDS/Named Pipe и platform SecretStore backend.

Контракт:
- SecretStore вызывается только по `key_id`; IPC caller не передаёт путь, секрет, capability или разрешённую область.
- Запись должна вернуть собственный key ID, точный `SessionContext` и capability digest.
- Provider сравнивает всю область: Station, Worker, DriverInstance, Artifact, Generation, Epoch, Session, Control Revision и Protocol Version.
- Нулевой capability digest, секрет короче 32 или длиннее 4096 байт, невалидный context и key mismatch отклоняются.
- Секрет передаётся в handshake только после успешной проверки; промежуточная запись и credential очищают secret bytes и capability digest через zeroize при Drop.
- Оба транспорта используют один provider contract; нет fallback provider и embedded key.

Добавлены тесты точного scope, попытки расширить Generation и запроса неизвестного key ID.

**Граница реализации:** это policy adapter, не OS SecretStore. Конкретный backend, защищённое хранение и выдача записей должны быть реализованы отдельно: Linux service-owned no-follow storage/ACL и Windows service-SID + DPAPI. Поэтому DEV581 **IMPLEMENTED / UNIT TESTS ADDED**, но production credentials и production Host composition пока **NOT ACCEPTED**. Не передавать тестовый MemorySecretStore в runtime host.


## 15. DEV582 — Linux Station Control SecretStore backend

Добавлен первый платформенный backend `LinuxStationControlSecretStore`:
- корневой каталог задаётся только trusted startup composition, должен быть абсолютным, без traversal/symlink-компонентов, принадлежать ожидаемому service UID и иметь точный mode 0700;
- credential file открывается относительно уже открытого directory FD через `openat(O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK)`, без доверия IPC path;
- после открытия проверяются regular-file type, service UID, точный mode 0600, single hard link и размер не более 8 KiB;
- root directory identity повторно сверяется по device/inode; symlink credential files отклоняются;
- JSON schema закрытая (`deny_unknown_fields`), schema version/key ID/session context валидируются; secret и capability hex декодируются с ограничением длины и zeroize на временных буферах;
- добавлены тесты отказа на symlink и чтения service-owned 0600 record.

`SessionContext` получил serde serialization/deserialization только для внутреннего typed record; handshake transcript wire encoding от этого не меняется.

**Ограничения:** backend пока не подключён к production composition root; установка каталога, ownership, provision/update/rotation/revocation tooling и проверка операционной политики ещё впереди. Windows DPAPI/service-SID backend не реализован. Linux unit tests и exact-head CI должны пройти до признания backend принятым. Никаких default credentials или test store в production нет.

**Статус:** IMPLEMENTED / CI PENDING; production credential path NOT ACCEPTED.


## 16. DEV583 — Windows Station Control SecretStore backend

Добавлен первый Windows backend `WindowsStationControlSecretStore`:
- DPAPI `CryptUnprotectData` в контексте текущей service account; UI prompts запрещены, entropy привязана к key ID;
- корень и файлы требуют владельца, совпадающего с заранее настроенным Service SID; DACL обязана существовать и содержит только allow ACE для этого Service SID;
- ACL открытого credential file проверяется через handle-based `GetSecurityInfo`, чтобы проверка относилась к уже открытому объекту, а не к повторному path lookup;
- файл открывается с `FILE_FLAG_OPEN_REPARSE_POINT`, reparse points отклоняются; bounded read, strict JSON schema, key ID/session context validation и zeroize plaintext/DPAPI output;
- добавлены базовые тесты отказа для некорректного Service SID и path traversal key ID.

**Ограничения:** installer-side provisioning каталогов/ACL и DPAPI Protect/write/rotation/revocation ещё не реализованы; production Host composition root всё ещё не подключает ни Linux, ни Windows backend. Windows exact-head CI обязателен: API/ABI и целевые функции проверяются компилятором Windows job. Реализация не считается production accepted до этих шагов и live credential round-trip под service SID и проверка installer provisioning.

**Статус:** IMPLEMENTED / EXACT-HEAD CI PENDING; production credential path NOT ACCEPTED.

## 17. DEV584 — Windows SecretStore DACL rights hardening

Повторная проверка Windows backend выявила, что DEV583 проверял SID владельца и SID получателей ACE, но не ограничивал сами права ACE. Одной проверки trustee SID недостаточно: ACL с тем же Service SID может содержать права изменения DACL/владельца или системные security rights.

В DEV584 validate_security_descriptor() дополнительно:
- отклоняет пустой DACL и DACL без ACE;
- отклоняет inherited ACE, чтобы эффективная политика не зависела от ACL родительского каталога;
- проверяет маску каждого allow ACE и запрещает нулевую маску, WRITE_DAC, WRITE_OWNER, ACCESS_SYSTEM_SECURITY и GENERIC_ALL;
- сохраняет прежнее требование: каждый ACE должен быть ACCESS_ALLOWED и относиться только к настроенному Service SID.

Добавлен unit test для запрещённых и допустимой ограниченной маски.

**Ограничения:** это дополнительная защита, а не замена installer-side ACL provisioning. Точный набор прав, выставляемый установщиком для каталога и credential file, ещё должен быть согласован с этим контрактом; root ACL по-прежнему проверяется path-based способом, а file ACL — по открытому handle. Windows compile/CI и live service-account DPAPI/ACL round-trip ещё не подтверждены.

**Статус:** IMPLEMENTED / EXACT-HEAD CI PENDING; production credential path NOT ACCEPTED.

## 18. DEV585 — Linux SecretStore create-only provisioning

Добавлен `LinuxStationControlSecretStore::provision()` как первая безопасная операция выдачи credentials:
- принимает только typed SessionContext, 32-byte capability digest и secret bytes; проверяет context, непустой digest и длину секрета 32..4096;
- формирует закрытую versioned JSON schema, временные secret/digest/serialized buffers очищаются через zeroize;
- создаёт файл относительно уже открытого service-owned directory FD через `openat(O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK)` с mode 0600;
- проверяет созданный объект по открытому FD: regular file, ожидаемый UID, точный mode 0600, один hard link;
- запись и `sync_all()` выполняются до успеха; при ошибке созданное имя удаляется через `unlinkat` относительно того же directory FD;
- существующий key ID никогда не перезаписывается.

Добавлены тесты create-only поведения, round-trip чтения точного scope, режима 0600 и отказа при невалидном материале.

**Ограничения:** API доступен только trusted in-process startup/installer composition и пока не подключён к CLI/installer или production Host root. Rotation/revocation остаются отдельной аудируемой операцией. Exact-HEAD Linux/Windows CI ожидается; production credential path NOT ACCEPTED.

**Статус:** IMPLEMENTED / EXACT-HEAD CI PENDING.

## 19. DEV586 — Linux credential hex serialization completion

При повторном просмотре полного файла после DEV585 обнаружено, что новый `provision()` использовал `encode_hex()`, но helper отсутствовал. Это compile blocker, поэтому добавлен lowercase hex encoder с фиксированным алфавитом и тест binary round-trip (включая `00`, `80`, `fe`, `ff`). Исправление включено до объявления DEV585 готовым.

**Статус:** source-level compile blocker исправлен; exact-HEAD Linux/Windows CI должен подтвердить сборку. Production credential provisioning по-прежнему не принят до installer integration, rotation/revocation и live end-to-end.

## 20. DEV587 — очистка capability digest при provisioning

Повторный security review Linux и Windows SecretStore выявил, что входной `capability_digest` (32 байта) копировался в hex-строку, но исходный массив оставался в стеке до перезаписи. Теперь аргумент mutable и обнуляется через `zeroize` сразу после сериализации записи; при отклонении входных параметров он также очищается до возврата ошибки. Секретный материал и сериализованный plaintext уже очищаются отдельными путями.

**Ограничение:** это best-effort очистка памяти Rust-переменных; она не является гарантией против копий в регистрах, allocator/runtime или crash dump. Нужны платформенные dump policy и тестирование в сервисном контексте. Exact-HEAD CI обязателен.

## 21. DEV588 — безопасный отзыв Linux credentials

Добавлен `LinuxStationControlSecretStore::revoke(key_id)`: поиск и удаление выполняются относительно закреплённого service-owned directory FD; перед удалением открытый объект проверяется по типу, UID, mode 0600 и link count 1; `O_NOFOLLOW` запрещает symlink; после `unlinkat` выполняется `fsync` каталога. Повторный отзыв отсутствующего ID возвращает `NotFound`. Тесты проверяют отзыв с последующим отказом load и защиту внешнего файла от symlink-цели.

**Ограничение:** метод сам по себе не отзывает уже выданные session keys и не заменяет предварительное fencing активных Worker sessions. Вызов должен идти из привилегированного audited lifecycle workflow: сначала Runtime revoke + endpoint disarm, затем удаление credential. Rotation пока выполняется через новый key ID и отдельный orchestration; автоматический atomic replace не добавлен.

## 22. DEV589 — отзыв Windows DPAPI credential по открытому handle

Добавлен `WindowsStationControlSecretStore::revoke(key_id)`. Credential открывается с `FILE_FLAG_OPEN_REPARSE_POINT` и правами DELETE/FILE_READ_ATTRIBUTES; проверяются тип объекта, отсутствие reparse point, ограничение размера и service SID/DACL через тот же открытый handle. Удаление выполняется `SetFileInformationByHandle(FileDispositionInfo)` на проверенном handle, а не `remove_file(path)` после отдельной проверки — это устраняет класс path verify/delete TOCTOU.

**Ограничения:** Windows API поведение должно быть подтверждено сборкой и интеграционным тестом на Windows под реальной SCM service identity/DPAPI profile. Отзыв не инвалидирует уже выданные session keys: lifecycle orchestration обязан сначала fence Runtime binding и disarm endpoint, остановить Worker и только затем revoke credential. Операция пока не подключена к production composition root и audited administrative command.

## 23. DEV590 — проверка фактической точки композиции Runtime (04.12.2026)

Проверены `avic-runtime-host.rs`, `host_control_runtime.rs`, `station_runtime_node.rs`, `station_control_uds.rs`, `station_control_named_pipe.rs`, `station_control_service.rs` и контракты `HostControlProvisioningDeps`.

### Подтверждено в исходниках
- `StationRuntimeNode` уже умеет запускать выделенный Station Runtime owner и платформенный authenticated control endpoint: Linux UDS / Windows Named Pipe. Он сохраняет единый replay guard и корректно останавливает endpoint до Runtime owner.
- `HostControlProvisioningDeps` требует resolver, admission authority, handshake authority, endpoint manager и Runtime control client; пустые реализации в production-контракте не предусмотрены.
- `SignedDriverAdmissionAuthority` и filesystem manifest resolver существуют как конкретные реализации.
- `HostPlatformEndpointAdapter` умеет оборачивать реальные Worker UDS / Named Pipe endpoint managers и использует общую монотонную шкалу Runtime.

### Блокирующее отсутствие
Поиск по текущему исходному дереву не выявил ни одной production-реализации `SessionHandshakeAuthority`. При этом `avic-runtime-host.rs` вызывает `HostControlRuntime::start_production`, а не `start_production_with_provisioning`, и прямо сообщает, что provisioning отключён. Поэтому перевод бинарника на provisioning сейчас был бы небезопасным и не может быть выполнен простой заменой вызова.

### Следующий технический этап
1. Реализовать production Supervisor-side Station Control transport client для Linux UDS и Windows Named Pipe: проверка OS peer identity, bounded absolute deadline, взаимный Hello/Challenge/Finish/Confirm, replay/session scope и zeroization.
2. На его основе реализовать конкретный `SessionHandshakeAuthority`, который связывает live `ProcessIdentity`, WorkerScope, artifact/generation/epoch и credential из platform SecretStore. Session ID и control revision должны выделяться доверенным владельцем, а не приниматься от Worker или IPC клиента.
3. Подключить `StationRuntimeNode` к реальному доверенному Station Artifact loader и platform SecretStore; только после этого собирать `HostControlProvisioningDeps` в composition root.
4. Выполнить положительный E2E: подписанный Artifact → admission → Worker READY → взаимная аутентификация → Runtime lane/binding → endpoint activation → telemetry в Point Runtime → fence/revoke/cleanup.

**Статус:** production provisioning остаётся намеренно выключенным. Это точное отражение текущего исходника, а не завершённая интеграция. Не объявлять Rust Runtime/Worker stack готовым до положительного E2E на Windows и Linux.

## 24. DEV591–DEV592 — Supervisor-side mutual handshake authority (04.12.2026)

Добавлен модуль `rust/avic-system-runtime/src/supervisor_session_authority.rs` и экспортирован из crate.

### Реализовано
- `SupervisorSessionHandshakeAuthority` реализует production-контракт `SessionHandshakeAuthority` и использует существующий `perform_supervisor_handshake` (Hello → Challenge → Finish → Confirm).
- Введены явные обязательные границы: `SupervisorSessionCredentialSource` (service-owned credential bridge), `LiveWorkerIdentityVerifier` (проверка живого OS process identity), `StationRuntimeTransportConnector` (подключение к Runtime с проверкой OS peer identity и absolute I/O deadline).
- Authority не принимает key ID, session context, PID/SID или секрет из Worker/IPC. Контекст поступает из доверенного credential source и проверяется против WorkerScope, PreparedWorkerInstance, Artifact Generation и Supervisor Runtime Epoch.
- Вся replay-защита хранится в одном Supervisor-lifetime `SessionReplayGuard`; poisoned guard, недоступный транспорт, неверный scope или handshake fail closed.
- Создаётся `BindingDescriptor` из подтверждённого криптографического контекста и capability digest; срок lease ограничен 1..300000 ms.
- Одноразовый credential zeroize-ится при Drop; handshake получает владение secret buffer.
- DEV592 добавил тестовые fixtures на полный WorkerSpec и проверки эскалации station/worker/driver/generation/epoch, capability digest и lease bounds.

### Что ещё не подключено и не считается готовым
Это composable authority, а не готовый платформенный transport. Конкретные production implementations трёх injected contracts пока обязательны: SecretStore-to-Supervisor credential bridge; Windows/Linux live Worker process verifier; Windows Named Pipe/Linux UDS client с реальной OS peer authentication и абсолютным deadline. Также session ID/control revision должны выдаваться доверенным provisioning owner и соответствовать точному active Artifact. Production composition root по-прежнему намеренно control-only.

**Не заявлять production handshake готовым** до реализации этих platform adapters и positive E2E на Windows + Linux.

## 25. DEV594 — Linux Supervisor → Station Runtime UDS connector

Добавлен `supervisor_station_transport_linux.rs`.

- Подключается к service-configured абсолютному UDS пути; путь и expected Runtime PID/UID/GID не принимаются из Worker/IPC.
- До передачи stream в handshake проверяет kernel `SO_PEERCRED` (PID, UID, GID) на подключённом сокете.
- Возвращает stream-обёртку с единым absolute deadline до 30 секунд для всех операций чтения/записи handshake; timeout не обновляется после каждого частичного чтения.
- Валидирует SessionContext и Supervisor-measured Worker ProcessIdentity; последнее не заменяет отдельный `LiveWorkerIdentityVerifier` в authority.
- Добавлены Linux tests на успешную проверку текущего процесса как Runtime peer и отказ при неверном ожидаемом PID.

**Ограничения:** UDS connector пока не включён в production composition root; expected Runtime PID/UID/GID должны приходить из доверенной конфигурации запуска. Connect выполняется через локальный Unix socket; абсолютный deadline применяется к протокольному I/O после connect. Windows Named Pipe connector и production SecretStore credential source / live Worker verifier ещё отсутствуют. Полный mutual handshake и E2E не заявляются готовыми до этих интеграций.


## 26. DEV596 — Windows Supervisor → Station Runtime Named Pipe connector

Добавлен модуль supervisor_station_transport_windows.rs и включён в crate только для Windows (cfg(windows)).

### Реализовано
- Supervisor подключается только к локальному AVIC Station Control Named Pipe с ожидаемым префиксом имени.
- До передачи stream в mutual handshake проверяется PID сервера через GetNamedPipeServerProcessId.
- Проверяется SID пользователя процесса сервера через process token (OpenProcess → OpenProcessToken → TokenUser).
- Дополнительно закрепляется FILETIME process creation token; одного PID недостаточно из-за риска повторного использования PID.
- Для overlapped ReadFile/WriteFile используется один абсолютный deadline на весь handshake stream (1..30 секунд); отмена зависшей операции выполняется через CancelIoEx.
- Нет default identity/credential и permissive fallback; connector требует trusted PID + process start token + SID.
- Добавлен unit test на отказ при отсутствующем pin и превышенном deadline.

### Ограничения и статус
- Connector пока composable и не подключён к production composition root.
- Ожидаемые PID/start token/SID должны поступать от доверенного Supervisor launcher, связанного с реальным Station Runtime process handle.
- Положительный Windows Named Pipe mutual-handshake integration test и проверка под SCM service identity ещё обязательны.
- Linux UDS connector также остаётся отдельным composable adapter; общий cross-platform production composition ещё не собран.
- На момент записи exact-HEAD CI для DEV596 запущен; результаты Windows Rust runtime job ожидаются. Локальная сборка в этом окружении не выполнялась.

**Статус:** Windows transport implementation added; TESTED pending exact-HEAD CI; ACCEPTED — NO. Production provisioning остаётся fail-closed и выключенным.
