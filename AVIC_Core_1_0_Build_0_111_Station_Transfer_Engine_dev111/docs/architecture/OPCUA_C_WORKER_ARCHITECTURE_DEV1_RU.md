# OPC UA C Worker — архитектура и план реализации DEV1

Статус: **DESIGN BASELINE / NOT IMPLEMENTED AS A PRODUCTION WORKER**. Документ фиксирует границы реализации и критерии допуска. Наличие `opcua-native-probe` не означает готовность драйвера.

## 1. Решение

OPC UA реализуется как отдельный нативный **C Worker** на базе open62541. Worker — отдельный процесс на каждый Driver Instance. Он не встраивается в Python Core и не переносит протокольный стек в Rust.

- Python AVIC Core: engineering/configuration plane, проект, компиляция bindings, права, лицензия, audit и импорт.
- Rust Supervisor: единственный владелец OS process lifecycle, watchdog, STOP v1, restart, containment и generation fencing.
- Rust Station Runtime: владелец Point/Signal state, quality, sequence, freshness и telemetry admission.
- OPC UA C Worker: только OPC UA protocol I/O, SecureChannel/Session, Browse/Read/Subscription и преобразование protocol result в общий Data Plane payload.
- Supervisor не проксирует telemetry и не является hot-path broker.

Реализация не создаёт собственный IPC/Data Plane transport. Она использует действующие `avic.driver.ipc` lifecycle envelope и общий `worker-data-plane-v1` SDK после прохождения их admission gates.

## 2. Существующее состояние на DEV1

В ветке исходной точки `1d5ea41319c8bf0bf3f99bb7d345b6dfbccffe1e` существует `native-workers/opcua-native-probe`:
- open62541 закреплён на upstream tag `v1.4.21`;
- включены MbedTLS encryption, parsing и subscriptions;
- реализованы CLI read/browse, ограничение Browse до 500 ссылок, проверка endpoint, запрет SecurityPolicy None, проверка NodeId и self-test;
- probe принимает пути к certificate/private key/trust certificate из CLI.

Это **диагностический probe**, не AVIC Worker: у него нет IPC lifecycle, доверенного Worker scope/generation, Supervisor STOP v1, Host-provisioned Data Plane descriptor, подписочного scheduler, point binding admission и package manifest. CLI-передача private-key path не переносится в production worker.

## 3. Протокольный профиль v1

### Включено в первый production read-only профиль
- OPC UA Client/ClientSession через `opc.tcp://`;
- endpoint discovery только в пределах явно заданного endpoint/host policy;
- SecureChannel с обязательной проверкой серверной цепочки доверия;
- MessageSecurityMode: Sign или SignAndEncrypt; SecurityPolicy None запрещена;
- Browse с bounded page size и обязательным освобождением continuation points;
- Read для точно заданных NodeId;
- MonitoredItems/Subscriptions с bounded queue, publishing interval и lifetime/keepalive limits;
- reconnect с bounded exponential backoff + jitter, затем восстановление Session/Subscription и повторная проверка NodeId bindings;
- типизированные значения и StatusCode/SourceTimestamp/ServerTimestamp;
- discovery кандидатов без автоматического создания AVIC объектов.

### Выключено
- OPC UA Write, Call, AddNodes/DeleteNodes, RegisterNodes и любые методы изменения сервера;
- anonymous endpoint selection;
- автоматическое принятие неизвестного server certificate;
- SecurityPolicy None и downgrade на более слабый режим;
- доверие к manufacturer/model из DisplayName, hostname или namespace URI без подтверждённого evidence;
- произвольные NodeId/endpoint из входящих событий без сопоставления с утверждённым manifest.

Команды записи могут появиться только после отдельного Command Engine contract: LEASE → ARB → VALID, ownership, fencing, generation, quality/interlock, ACK отдельно от физического readback. Никакого прямого обхода через OPC UA Session.

## 4. Идентификаторы и namespace

В AVIC binding сохраняет внешний идентификатор OPC UA, а не только строковый индекс namespace:
- server application URI / endpoint identity;
- namespace URI;
- identifier type: Numeric, String, Guid или Opaque;
- identifier value;
- attribute id (для первой версии Value = 13);
- AVIC point_id.

Namespace index является локальным индексом конкретной Server NamespaceArray и может измениться после рестарта/изменения сервера. При каждом создании Session Worker разрешает namespace URI в текущий namespace index и отклоняет binding, если URI отсутствует или неоднозначен. Нельзя считать `ns=2;i=123` неизменным глобальным ID без namespace URI.

## 5. Типы и качество

Минимальная таблица преобразования:
- Boolean → bool;
- SByte/Byte/Int16/UInt16/Int32/UInt32/Int64/UInt64 → соответствующий целочисленный тип с проверкой диапазона JSON/AVIC;
- Float/Double → конечное число; NaN/±Inf не публикуются как GOOD;
- String → UTF-8 string с byte limit;
- DateTime → UTC timestamp с сохранением семантики SourceTimestamp;
- ByteString → ограниченное base64 значение, только если Point binding допускает binary;
- массивы/структуры/ExtensionObject → отдельная schema-aware поддержка; до неё отклонять, не сериализовать произвольным blob.

OPC UA StatusCode преобразуется в AVIC Quality по явной таблице. GOOD допускается только при успешном чтении/notification и валидном типе. Uncertain остаётся Uncertain; Bad/communication loss не превращается в GOOD. Отсутствующий SourceTimestamp остаётся null; ReceivedAt не подменяет его. ServerTimestamp хранится отдельно в diagnostics/metadata, если доступен.

## 6. Безопасность

- open62541 version закрепляется точно; обновление зависимости требует отдельной проверки CVE/changelog, Windows/Linux build и regression suite.
- Server certificate проверяется против Host-provisioned trust list; неизвестный/просроченный/неподходящий сертификат — fail closed.
- Client certificate/private key предоставляется через отдельный Host credential provisioning interface с минимальным scope. Worker не читает SecretStore, не принимает key path из обычной конфигурации и не пишет секреты в stdout/stderr/diagnostics.
- Trust list / revocation policy / certificate rotation должны иметь version/digest и быть привязаны к Driver Instance generation.
- Запрещены automatic trust-on-first-use и тихое принятие сертификата после reconnect.
- Ограничить endpoint length, NodeId length, Browse result count, subscriptions, monitored items, payload bytes, outstanding requests, request deadlines, retry budget и RSS.
- Все строки/URI/NodeId из сервера считать недоверенными данными; логировать безопасно с truncation и escaping.

## 7. Lifecycle и IPC

Worker обязан реализовать текущий `DRIVER_SDK_V1_IPC_CONTRACT_RU.md`:
1. strict 4-byte big-endian length prefix, max frame 1 MiB, duplicate JSON key rejection;
2. hello с фиксированными driver_id/capabilities/contract versions;
3. Supervisor-authenticated scope: installation/project/station/driver_instance/worker/generation;
4. initialize/configure/start с schema validation и no-secret config;
5. readiness только после готовности внутреннего state machine; сам факт TCP connect не означает RUNNING;
6. discover/read/status/diagnostics/fault events с correlation/sequence и bounded queues;
7. STOP v1: немедленно прекратить новые операции, отменить/закрыть OPC UA Session/Subscriptions/transport, выдать ровно один correlated stop_ack, затем ждать EOF и завершить процесс;
8. не принимать legacy shutdown как замену STOP v1; не выпускать frame после stop_ack.

Никакая команда Worker не может менять свой station, Driver Instance, Worker ID или generation.

## 8. Data Plane

Telemetry идёт напрямую C Worker → authenticated per-Worker Runtime ingress lane через общий C SDK; Supervisor не находится в data path.

- Descriptor и point bindings поступают только от Host после authenticated staged startup.
- Artifact generation не равен Runtime generation. В descriptor используются только runtime_generation/session/epoch, полученные после READY и Runtime ActivateBinding.
- Worker публикует только point_id из immutable allowlist и только в своей session/generation.
- Sequence строго монотонен в рамках активной session; reconnect/restart получает новую generation/session.
- Каждая lane имеет собственные item/byte limits, fairness, counters и backpressure.
- Runtime ACK подтверждает admission frame, не запись в Historian и не физическое состояние оборудования.
- До завершения C transport + payload codec + OS identity + Runtime admission + exact-head tests Data Plane не включается в production registry.

## 9. Структура будущего Worker

Предлагаемые модули внутри `native-workers/opcua-c-worker`:
- `ipc_framing.c/.h` — bounded framing и strict envelope codec;
- `worker_scope.c/.h` — immutable identity/generation и lifecycle state;
- `config.c/.h` — strict schema, limits, endpoint/security policy;
- `security.c/.h` — certificate/trust provisioning adapter; никаких секретных путей из JSON;
- `nodeid_binding.c/.h` — namespace URI resolution и NodeId parsing;
- `ua_session.c/.h` — connect/disconnect/reconnect state machine;
- `ua_browse.c/.h` — bounded Browse/continuation handling;
- `ua_read.c/.h` — typed read + StatusCode mapping;
- `ua_subscription.c/.h` — monitored item lifecycle and bounded notifications;
- `telemetry.c/.h` — point binding validation + common Data Plane SDK;
- `main.c` — IPC event loop, cancellation and STOP v1.

Точный список может уточняться при реализации, но не должен дублировать общий SDK или создавать второй IPC transport.

## 10. Этапы и критерии выхода

| Этап | Результат | Gate |
|---|---|---|
| DEV1 | Этот архитектурный baseline; зафиксированы границы probe/worker | review |
| DEV2 | Worker process shell: IPC framing, hello/initialize/configure/start/STOP v1, без полевого I/O | Linux + Windows contract tests, malformed/oversize/EOF/fault tests |
| DEV3 | Strict OPC UA config, cert/trust provisioning, endpoint and namespace-aware NodeId bindings | positive/negative security tests, no secret leakage |
| DEV4 | Secure Session + bounded Browse + typed Read | OPC UA simulator integration, timeout/cancel/reconnect tests |
| DEV5 | Subscriptions + quality/timestamp mapping + bounded scheduler | overflow, keepalive, sequence, stale notification, reconnect tests |
| DEV6 | Host staged-start + authenticated Runtime Data Plane ingress | runtime_generation/session fencing, process identity, allowlist, rollback/quarantine |
| DEV7 | signed artifact manifest, SBOM, Windows/Linux release CI | exact SHA CI + fault injection |
| DEV8 | hardware/interoperability/soak acceptance | multiple server vendors, certificate rotation, load and recovery evidence |

Ни один этап не считается пройденным только по наличию исходников. До DEV6 Worker не публикует telemetry в production Point Runtime. До Windows/Linux exact-head CI и hardware/soak gate статус остаётся NOT ACCEPTED.

## 11. Обязательная тестовая матрица

- IPC: fragmented header/body, EOF mid-frame, zero/oversize frame, duplicate JSON keys, invalid UTF-8, unknown kind/version, stale generation, sequence duplicate/gap, wrong scope, STOP ACK correlation, trailing frame.
- Security: None rejected, unsupported policy rejected, wrong hostname/application URI, untrusted/expired/revoked cert, cert rotation, wrong client key, trust-list mutation, no secrets in logs.
- NodeId: all four identifier forms, namespace URI reorder, missing/duplicate namespace URI, numeric overflow, malformed GUID/Base64, overlong strings.
- Browse: empty/large result, continuation release, bad continuation, timeout, server disconnect, hostile names.
- Read/types: all scalar types, integer boundaries, NaN/Inf, invalid UTF-8, arrays/ExtensionObjects rejected until supported, StatusCode severity, null SourceTimestamp.
- Subscription: queue overflow, duplicate/out-of-order notification, sequence gaps, keepalive/lifetime expiry, server transfer support/unsupported, reconnect and resubscribe.
- Isolation: one server/Worker stalled while another progresses; per-worker/global caps; no starvation.
- Lifecycle: crash before READY, timeout, STOP ACK lost, EOF/reap timeout, restart fencing, compensation failure/quarantine.
- Platform: Linux and Windows x86_64; GCC/Clang and MSVC/MinGW toolchain policy declared by CI.

## 12. Статус DEV1

- **FOUNDATION PRESENT:** диагностический open62541 probe, endpoint/security-policy/NodeId validation, bounded Browse.
- **DESIGN BASELINE ADDED:** production Worker boundary, security, bindings, data plane and staged implementation gates.
- **NOT IMPLEMENTED:** production IPC worker, cert broker, subscriptions runtime, typed telemetry publisher, Rust Host staged-start integration, signed release artifact.
- **NOT TESTED HERE:** no CMake configure/build/CTest, no Linux/Windows CI and no hardware server run.
- **READINESS:** OPC UA C Worker = design stage; not deployable and not production-ready.
