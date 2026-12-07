# ADR — Station Acquisition Dispatch между Rust Runtime и C Workers

**Статус:** SPECIFIED; начальные Rust schema/codec/framing внесены в PR #186, но live IPC endpoints, C Worker migration, CI acceptance и end-to-end acquisition не подтверждены  
**Дата:** 2026-12-07  
**Область:** Rust Station Runtime, Rust Supervisor, C Protocol Workers, Worker IPC, BACnet/IP, BACnet MS/TP, Modbus TCP, Modbus RTU  
**Связанные решения:** `ADR_HTML5_RUST_PYTHON_RETIREMENT_RU.md`, `ADR_UNIVERSAL_DRIVER_SDK_RU.md`, `ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`, `ADR_PROTOCOL_DRIVERS_C_WORKERS_ONLY_RU.md`

## 1. Контекст и установленный разрыв

Текущая основа содержит три разные возможности, которые пока не образуют законченный путь опроса:

1. Rust `AcquisitionScheduler` формирует bounded acquisition jobs, учитывает период, timeout, один in-flight запрос на Worker, sequence и блокировку Worker после timeout.
2. Worker Data Plane v1 описывает Worker handshake/telemetry delivery и ACK/NACK. Его текущий wire contract не определяет полный двусторонний протокол выполнения acquisition jobs.
3. Station Runtime принимает проверенную телеметрию и владеет canonical Point/Signal state. Само наличие ingress не доказывает, что scheduler dispatch-ит задания в C Worker или что завершённый read связан с правильным Point binding.

Следовательно, нельзя заявлять завершённый путь BACnet/Modbus acquisition-to-tree. Этот ADR определяет недостающую границу, но не объявляет её реализованной.

## 2. Решение: три раздельных канала

### 2.1 Supervisor Control Plane

Владелец — Rust Supervisor. Канал предназначен только для:
- создания и завершения процесса;
- initialize/configure/start/stop;
- watchdog, heartbeat процесса, restart budget и quarantine;
- process identity, executable digest, session establishment и fencing;
- подготовки/отзыва Worker endpoint и безопасной передачи несекретной конфигурации.

Supervisor не является транзитным узлом циклических read jobs, телеметрии или физических команд. Он не должен принимать на себя hot-path маршрутизацию данных.

### 2.2 Station Acquisition Dispatch

Владелец семантики — Rust Station Runtime. Он передаёт задания непосредственно активной, аутентифицированной сессии соответствующего C Worker через выделенный bounded IPC request/response lane.

Этот канал является отдельным versioned contract (рабочее имя `avic.worker.acquisition`), не расширением по смыслу `avic.driver.ipc` lifecycle protocol и не переопределением telemetry-only Worker Data Plane v1.

- Runtime создаёт dispatch только после проверки active binding, Worker identity, session, Artifact Generation и epoch.
- Supervisor обеспечивает жизненный цикл процесса и авторизованную регистрацию endpoint; он не проксирует содержимое read jobs.
- Endpoint и session keys принадлежат Runtime/Data Plane boundary; секреты и ключевой материал не передаются в payload задания.
- Wire framing v1 зафиксирован в Rust `acquisition_frame.rs` как отдельный `AVAQ` протокол; он не расширяет `AVWK` telemetry framing.
- Заголовок `AVAQ` — 36 bytes, big-endian: magic `AVAQ` (u32), major/minor (u16/u16), header size (u16), message kind (u16), flags (u32), payload length (u32), per-direction frame sequence (u64), correlation ID (u64).
- Payload — UTF-8 JSON typed contract; максимальный размер 1 MiB. Unknown major, unsupported minor, kind, flags, malformed length, zero sequence/correlation и oversized payload отклоняются fail-closed.
- Message kinds: `READ_REQUEST=1`, `DISPATCH_ACCEPTED=2`, `PROTOCOL_RESPONSE=3`, `READ_RESULT=4`, `NACK=5`. `POINT_PUBLISHED` остаётся внутренним подтверждением Station Runtime, не Worker frame.
- Frame `sequence` — монотонный sequence сообщений конкретного направления/сессии; `dispatch_sequence` — семантический номер acquisition job. Они не взаимозаменяемы: один dispatch может породить несколько независимо sequenced событий.
- Sequence guard поддерживает только exact-byte retry с теми же kind/correlation; тот же sequence с изменённым payload отклоняется. Gaps фиксируются, replay/out-of-order отвергаются.
- Windows Named Pipe и Linux UDS остаются отдельными transport implementations; ни один endpoint не считается реализованным только из наличия framing codec. Оба обязаны иметь kernel peer identity, finite I/O deadlines, bounded queues и Windows/Linux conformance tests.
- Канал bounded по числу запросов, байтам и времени; нет неограниченных очередей или скрытого catch-up burst.

### 2.3 Telemetry Data Plane

Владелец — Rust Station Runtime. C Worker публикует фактически полученные значения через аутентифицированный telemetry ingress. Runtime проверяет identity/session/generation/epoch/sequence/binding/quality и только затем обновляет Point Runtime.

Acquisition response не является автоматическим разрешением обойти Station Point validation. Результат чтения и telemetry publication должны иметь проверяемую связь через `task_id`, `dispatch_sequence`, source identity и canonical point binding.

## 3. Семантический контракт Acquisition v1

Typed JSON payload schema задаётся `acquisition_contract.rs`; binary frame framing задаётся `acquisition_frame.rs`. Все реализации обязаны поддерживать следующие поля и семантику.

### 3.1 Read Request: Runtime → Worker

Обязательные поля:
- `contract`: `avic.worker.acquisition`;
- `major_version`, `minor_version`;
- `station_id`, `artifact_id`, `generation`;
- `worker_id`, `driver_instance_id`;
- `worker_epoch`, `worker_session_id`;
- `task_id`, `dispatch_sequence`, уникальный `correlation_id`;
- `transport`: точное значение из manifest/capabilities;
- `operation`: строго типизированная protocol operation;
- `point_bindings[]`: canonical Point ID и соответствующий protocol object/register/property mapping;
- `issued_at`, `deadline`, `timeout_ms`.

Запрос не принимает произвольные shell arguments, executable path, секреты или невалидированные protocol payloads. Worker обязан отклонить неизвестную версию, операцию, transport, поле или capability fail-closed.

### 3.2 Read Result: Worker → Runtime

Обязательные поля:
- все correlation/fencing identifiers исходного задания;
- `outcome`: `SUCCESS`, `PARTIAL`, `PROTOCOL_ERROR`, `TIMEOUT`, `UNSUPPORTED`, `CANCELLED`;
- `completed_at_ns`;
- bounded `results[]`, каждый результат с canonical `point_id`, typed JSON value, protocol quality, optional source timestamp и optional bounded status code;
- receive timestamp добавляет Runtime на границе ingress; Worker не подменяет его временем устройства;
- диагностический код без секретов и неограниченных сырых payloads.

Worker не имеет права подменять `station_id`, `generation`, `worker_id`, `worker_epoch`, `session_id`, `task_id` или sequence. Runtime не доверяет этим полям только потому, что они пришли в сообщении: они сверяются с активным dispatch ledger и authenticated endpoint session.

### 3.3 ACK semantics

Нельзя смешивать:
- `DISPATCH_ACCEPTED`: Worker принял задание в bounded execution slot;
- `NACK`: Worker/endpoint отклонил dispatch до начала протокольной операции с типизированным reject code;
- `PROTOCOL_RESPONSE`: протокол вернул ответ/ошибку;
- `READ_RESULT`: результат декодирован и сопоставлен с binding;
- `POINT_PUBLISHED`: Station Runtime принял значение в Point Runtime.

Ни один из этих статусов не является физическим readback подтверждением команды записи. Acquisition v1 — read-only; операции физической записи остаются только в Rust Command Engine с OWN, Authority/Lease, arbitration, fencing, quality/interlock и отдельным outcome/readback contract.

## 4. Scheduler и backpressure

- Scheduler остаётся Station-owned и protocol-neutral.
- Максимум один in-flight acquisition request на Worker сохраняет sequential driver IPC и не позволяет медленному serial device накапливать неограниченную очередь.
- Worker с просроченным запросом переводится в blocked/quarantined acquisition state. Один timeout не доказывает остановку старого процесса.
- Снять блокировку можно только после подтверждённой новой authenticated Worker session с новым epoch и новым session ID.
- Повторная доставка того же `task_id + dispatch_sequence` должна быть идемпотентна; старые/дублированные/неожиданные результаты отклоняются.
- Нельзя повторять физическую операцию автоматически, если её семантика не read-only и не идемпотентна. Этот ADR не разрешает write operations.
- Missed periods coalesce; после задержки запрещён неограниченный catch-up burst.
- Worker lane, Runtime ingress, result batch и diagnostics имеют count+byte limits, deadlines, counters и явную overflow policy.
- Partial result не превращается в GOOD для отсутствующих точек. Каждая точка получает собственные quality/freshness semantics.

## 5. Протокольные ограничения

- **BACnet/IP:** ReadProperty/ReadPropertyMultiple поддерживаются только при явной capability и валидной объектно-свойственной привязке; device/object/property identity не угадывается.
- **BACnet MS/TP:** serial token/bus timing, retry и device turnaround принадлежат BACnet C Worker; Runtime планирует bounded jobs, но не вмешивается в MS/TP state machine.
- **Modbus TCP:** function code, unit ID, address/count и response length валидируются до dispatch и повторно в Worker.
- **Modbus RTU:** baud/parity/stop bits, turnaround, frame timeout, CRC, bus arbitration и serial port ownership принадлежат Modbus C Worker; один последовательный порт не исполняет параллельные запросы, если драйвером явно не доказана безопасная сериализация.
- Никакие manufacturer/model/device instance данные не выводятся догадкой. Discovery observations должны быть подтверждены до создания canonical bindings.

## 6. Полный acquisition-to-tree путь

`Station Artifact` → `Station Runtime binding activation` → `AcquisitionScheduler.poll()` → `Runtime dispatch validation` → `authenticated Worker acquisition lane` → `C Worker protocol read` → `validated Read Result` → `Worker telemetry ingress` → `StationRuntime Point/Signal validation` → `Point snapshot/delta` → `Engineering Tree / Mimic / Trend / Alarm consumers`.

Обязательные инварианты:
1. Scheduler не запускает процессы и не управляет lifecycle.
2. Supervisor не переносит telemetry или acquisition hot path.
3. Worker не публикует значение в произвольный Point ID без активного binding.
4. Runtime отвергает stale generation/epoch/session, duplicate sequence, mismatched correlation и неизвестные point bindings.
5. ACK получения read job не равен успешному протокольному чтению.
6. Отсутствие/ошибка чтения обновляет quality/freshness согласно политике точки, а не оставляет старое значение незаметно GOOD.
7. HTML Workbench получает только Runtime snapshots/deltas и не опрашивает драйвер напрямую.
8. Станция продолжает acquisition независимо от открытой страницы, количества клиентов и доступности Supervisor PC/cloud.

## 7. Обязательные тесты до статуса IMPLEMENTED

### Contract/conformance
- C/Rust golden vectors для каждого message kind и версии;
- неизвестная major/minor, поле, operation, transport и capability;
- payload length/count/byte caps и malformed encoding;
- duplicate/replay/out-of-order correlation и dispatch sequence;
- mismatched Station/Artifact/Generation/Worker/Epoch/Session/Point binding;
- stale session после restart и generation activation.

### Runtime/failure
- worker unavailable/not READY, endpoint revoke, process crash и restart;
- timeout с поздним ответом от старого процесса;
- partial BACnet/Modbus response, protocol exception, invalid value/type;
- full request lane, full telemetry lane, bounded quarantine и recovery;
- serial slow device не блокирует другой Worker/Station;
- no catch-up burst после длительной паузы;
- Windows named-pipe и Linux UDS qualification, если эти transports выбраны;
- power loss/process kill/network loss и восстановление с новым session/epoch.

### End-to-end
- реальный BACnet/IP Worker и Modbus TCP Worker;
- BACnet MS/TP и Modbus RTU на реальном serial hardware;
- значение появляется в одном canonical Point ID с правильным Quality/timestamps;
- тот же Point доступен в Engineering Tree, FBD bindings, Mimic и Trend без отдельного shadow point;
- измерения latency/jitter и CPU/RAM при 1k/10k/50k configured points.

## 8. Границы реализации и статусы

| Возможность | Статус на момент ADR |
|---|---|
| Scheduler plans bounded read jobs | PRESENT IN SOURCE; prior Linux failure had an explicit lock-release fix added in PR #186; latest CI pending |
| Telemetry Data Plane v1 framing/ingress | PRESENT IN SOURCE; not proof of acquisition dispatch |
| Typed request/result schemas + `AVAQ` frame codec | IMPLEMENTED IN PR #186; CI pending |
| Authenticated Acquisition IPC endpoints (Windows/ Linux) | NOT IMPLEMENTED |
| Scheduler → authenticated Worker dispatch adapter | NOT VERIFIED / NOT IMPLEMENTED |
| C BACnet/Modbus read execution through this contract | NOT VERIFIED |
| Read Result → Point Runtime end-to-end | NOT VERIFIED |
| BACnet/IP + Modbus TCP hardware acceptance | NOT VERIFIED |
| BACnet MS/TP + Modbus RTU hardware acceptance | NOT VERIFIED |
| Full acquisition-to-tree pipeline | NOT IMPLEMENTED / NOT ACCEPTED |

No claim of performance, industrial readiness, or production support follows from this ADR.

## 9. Последовательность реализации

1. Semantic contract and `AVAQ` v1 frame format frozen in Rust schema/codec; C/Rust golden vectors must be kept identical.
2. Complete CI conformance for Rust schema, frame codec, ledger lock ownership and Windows/Linux builds.
3. Implement authenticated Runtime-owned bounded duplex Acquisition endpoints (Windows Named Pipe and Linux UDS) with per-session sequence guard.
4. Connect scheduler jobs to active authenticated Worker sessions without routing through Supervisor; maintain one in-flight job per Worker.
5. Migrate C BACnet/IP and Modbus TCP Workers to the separate `AVAQ` lane while keeping lifecycle/configuration on Supervisor Control Plane.
6. Convert validated read results to canonical telemetry ingress and Station Point updates; apply timeout/quality/freshness policy.
7. Add BACnet MS/TP + Modbus RTU serial profiles and hardware qualification.
8. Add Windows/Linux end-to-end, fault injection and performance tests.
9. Only then expose acquisition state and live values as accepted Engineering Tree functionality.



## 10. Linux UDS Acquisition endpoint — implementation contract

The existing `worker_uds.rs` is a telemetry-only AVWK endpoint. It is a security/transport reference, not an Acquisition endpoint and MUST NOT be extended to accept AVAQ frames. The AVAQ listener is a separate Runtime-owned adapter with its own socket path, protocol decoder, session state and bounded request/result queues.

### 10.1 Endpoint creation and peer admission

- Runtime creates one socket endpoint per active Worker session only after the Supervisor-pinned process identity and active Station binding are available.
- Socket path is derived from a service-owned canonical absolute runtime directory; reject symlink directories, parent traversal, unexpected owner and group/world permissions.
- Runtime directory mode is 0700; socket mode is 0600. Never accept a socket path, UID, PID or executable path from an AVAQ payload or an untrusted Worker.
- On accept, obtain kernel peer credentials with Linux `SO_PEERCRED`. Compare PID/UID/GID with the expected Worker identity and independently verify the PID start token/executable identity against the Supervisor-measured process identity. A matching `worker_id` inside the frame is not authentication.
- Recheck process identity around credential verification to reduce PID-reuse races. Reject and close any peer mismatch before reading or dispatching a request.
- Construct `AuthenticatedAcquisitionBinding` only after OS peer authentication succeeds. Bind Station ID, Artifact ID, Artifact Generation, Worker ID, Driver Instance ID, Worker Epoch and Session ID from trusted Runtime/Supervisor state, never from the peer's self-asserted identity.
- One endpoint/session is bound to one Worker process epoch. On revoke, process exit, lease expiry or generation activation, close the stream and invalidate the binding. A replacement process requires a strictly newer epoch and a fresh session; do not re-arm the old socket identity.

### 10.2 AVAQ stream handling

- Use the existing 36-byte AVAQ header and typed payload codec; do not wrap AVAQ in AVWK or the legacy JSON stdio protocol.
- Read the fixed header first, validate magic/version/header length/kind/flags/payload length/sequence/correlation, then allocate at most the validated 1 MiB payload. Reject truncated frames, zero identifiers, unsupported kinds and oversized lengths before JSON decode.
- Use exact frame bytes for duplicate detection. An exact retransmission may be acknowledged idempotently; the same sequence with changed bytes, stale sequence, gap outside the defined recovery policy or mismatched correlation closes/rejects the session. Never commit inbound sequence state before the typed frame and active request have passed validation.
- Keep per-direction frame sequence independent from `dispatch_sequence`. One dispatch may produce `DISPATCH_ACCEPTED`, one or more `PROTOCOL_RESPONSE` events, then one terminal `READ_RESULT` or `NACK`.
- Enforce one in-flight read per Worker session. The transport adapter must not create an unbounded task per frame or block the Station Runtime owner loop on socket I/O.
- Use finite read/write deadlines and bounded queues with both item and byte budgets. Queue saturation returns a typed NACK/backpressure result; it must not silently drop a request or allocate without limit.
- A disconnect, timeout or malformed frame quarantines the current dispatch. A late result from the old stream cannot complete a later dispatch or update Point Runtime.

### 10.3 Ownership and integration boundary

- Station Runtime owns scheduler dispatch, the active dispatch ledger, the authenticated AVAQ session state and acceptance of results.
- Supervisor remains the sole process lifecycle owner and supplies trusted process identity/session admission; it does not forward acquisition frames.
- C Worker owns BACnet/Modbus protocol execution. It receives only validated read-only operations and canonical point bindings.
- AVAQ `READ_RESULT` is validated against the exact in-flight request and authenticated binding, then passed through the existing canonical telemetry ingress/Point Runtime validation path. The socket adapter must not write Point state directly.
- `AVWK` remains telemetry publication; `AVAQ` remains read-job dispatch/result. Separate socket paths, codecs, counters, quotas and tests are mandatory.

### 10.4 Linux UDS acceptance tests

1. Valid peer PID/UID/GID + matching process start token is admitted; wrong PID, UID, GID, executable identity or reused PID is rejected.
2. Symlink directory, non-canonical path, wrong owner, permissive directory/socket mode and pre-existing socket path are rejected.
3. Correct AVAQ golden vectors pass; AVWK frames, legacy JSON IPC, unknown kinds, malformed headers, truncated payloads and payloads over 1 MiB are rejected.
4. Stale Artifact Generation, Worker Epoch, Session ID, Driver Instance ID, task, dispatch sequence, correlation or Point binding is rejected.
5. Exact duplicate is idempotent; changed duplicate, replay and invalid sequence do not mutate session state.
6. One in-flight request is enforced; queue item/byte caps and finite deadlines hold under a slow or non-reading peer.
7. Worker exit, endpoint revoke, generation activation and socket disconnect close the old session; a late frame cannot publish.
8. End-to-end test proves Scheduler → AVAQ UDS → C test Worker → AVAQ result → canonical Point Runtime, without Supervisor hot-path proxying.

**Status:** this section is the implementation contract only. It does not claim that an AVAQ UDS listener, OS peer-auth adapter, Scheduler dispatch loop, C Worker AVAQ client or end-to-end test exists. Those remain implementation work in PR #186 or a dependent implementation PR.
