# ADR: AVIC Command Engine → C Worker Dispatch v1

Статус: **ARCHITECTURE APPROVED / IMPLEMENTATION REQUIRED / PHYSICAL WRITE DISABLED UNTIL ACCEPTANCE**  
Дата: 06.12.2026  
Область: Rust Station Runtime, Rust Command Engine, authenticated C Worker sessions, BACnet/IP и Modbus TCP/RTU как первые field-write adapters.

## 1. Решение

Физическая команда проходит только через Rust Station Runtime Command Gateway / Command Engine. Ни Workbench, ни FBD block, ни AI, ни API, ни C Worker не имеют обходного пути к полевому write.

Единая последовательность допуска:

`LEASE → ARB → VALID → DISPATCH → DEVICE_ACK → READBACK`

Первые три этапа обязательны до отправки команды. `DEVICE_ACK` и `READBACK` — разные доказательства и никогда не объединяются.

- **LEASE**: действующий Access Lease, пользователь/сервисная идентичность, scope Station/Equipment/Point, срок, отзыв, RBAC и step-up policy для критичных действий.
- **ARB**: владение командой, priority arbitration, fencing epoch/generation, исключение конкурирующих владельцев и ручных/автоматических источников согласно политике.
- **VALID**: тип/диапазон/единица/направление/режим точки, качество и свежесть необходимых входов, активные interlocks, permissives, equipment state, безопасный timeout и допустимость команды для текущего Artifact.
- **DISPATCH**: отправка через закреплённую Worker session, Driver Instance, Source ID и generation. Команда не передаётся через Supervisor как hot-path broker.
- **DEVICE_ACK**: Worker сообщает результат протокольной транзакции (например, подтверждение записи BACnet/Modbus либо протокольный отказ). Это не подтверждает физическое движение/состояние оборудования.
- **READBACK**: независимое новое наблюдение от полевого устройства через telemetry ingress и Point Runtime. Сверяется с целью, quality, freshness и допустимым временем достижения.

До реализации всех этапов и прохождения Acceptance Gate все существующие команды остаются `SIMULATION_ONLY`; физический write запрещён.

## 2. Владение и границы

### 2.1 Rust Station Runtime / Command Engine

Единственный владелец:
- canonical Command ID и state machine;
- Access Lease, command ownership, priority arbitration и fencing;
- validation, quality/freshness, interlock/permissive evaluation;
- timeout, cancellation, retry policy, deduplication и audit trail;
- correlation Worker response с исходной командой;
- readback matching и окончательное состояние команды.

Command Engine работает независимо от FBD scan и telemetry ingress: ожидание Worker/устройства не блокирует цикл FBD. Командные очереди bounded, имеют отдельные ресурсы, deadline и приоритеты.

### 2.2 Rust Supervisor

Единственный владелец OS process lifecycle C Workers, startup/readiness, watchdog, restart, quarantine и session process identity. Supervisor не принимает решения о допуске физической команды, не арбитрирует priority и не проксирует command payload.

### 2.3 C Worker

C Worker выполняет только разрешённую протокольную транзакцию в пределах выданной сессии и manifest capabilities:
- проверяет формат и scope сообщения;
- проверяет generation/session/epoch и дедлайн;
- проверяет, что operation/point binding разрешены подписанным Station Artifact manifest;
- выполняет конкретную протокольную запись;
- возвращает DEVICE_ACK / DEVICE_NACK с protocol result и диагностикой.

Worker не выдаёт Access Lease, не определяет приоритет, не меняет владельца команды, не снимает interlock, не трактует качество и не объявляет физическое состояние подтверждённым.

### 2.4 Разделение каналов

Command dispatch — отдельный authenticated, bounded, non-lossy control lane между Station Runtime и соответствующим C Worker. Он не использует telemetry ingress queue и не смешивает command ACK с telemetry ACK/NACK.

- Telemetry: C Worker → Station Runtime.
- Command: Station Runtime → C Worker → protocol device.
- Device response: C Worker → Station Runtime по command correlation.
- Physical readback: устройство → C Worker telemetry → Station Runtime Point Runtime.

Supervisor остаётся control plane и не переносит эти hot-path payload.

## 2.2 Реализованный wire-contract (без transport/dispatch)

В Runtime добавлен типизированный контракт Command Channel v1 (command_channel.rs): отдельная версия протокола, correlation ID, строгая JSON-схема без неизвестных полей, bounded frame 64 KiB, ограниченные идентификаторы и monotonic deadline. Контракт связывает Worker ID, Driver Instance, Station, Artifact, Generation и Fencing Epoch с доверенным binding. Modbus FC05/06/15/16 проверяет соответствие function code и типа значения, а также лимиты записи. BACnet WriteProperty проверяет object/property/index, datatype, допустимый device/object instance и priority 1..16. Ответ DEVICE_ACK/NACK имеет отдельный correlation ID.

Дополнительно реализовано общее bounded stream framing: 4-байтовый big-endian length prefix для command и DEVICE_ACK/NACK, чтение одного кадра с ограничением 64 KiB, корректное различение чистого EOF и усечённого/нулевого/слишком большого кадра. Эти функции предназначены для повторного использования Linux UDS и Windows Named Pipe адаптерами; сами OS endpoints и peer authentication command lane ещё не реализованы.

Это только wire-contract и unit tests: IPC transport, OS peer authentication, production dispatch, протокольные записи и readback ещё не реализованы. Физическая запись остаётся запрещена.

## 3. Command envelope

Команда должна иметь типизированный envelope с обязательными полями:

| Поле | Назначение |
|---|---|
| protocol_major/minor | Независимая версия Command Channel |
| command_id | Глобально уникальный неизменяемый ID команды |
| correlation_id | Связь dispatch и DEVICE_ACK/NACK |
| station_id / artifact_id | Точная Station и активный подписанный Artifact |
| generation / fencing_epoch | Защита от старого владельца/Worker |
| worker_id / driver_instance_id | Единственный адресат из trusted Registry |
| source_id / point_id | Закреплённая точка и источник |
| operation | Типизированная операция, не произвольный протокольный payload |
| typed_value | Значение с типом и единицей, где применимо |
| priority | Приоритет из ограниченного enum; клиент не может сам назначить произвольный уровень |
| lease_id / principal_id | Основание полномочия, проверяемое Runtime, не доверяемое Worker |
| issued_at / expires_at | Время выдачи и абсолютный deadline |
| idempotency_key | Защита от повторной доставки одной команды |
| manifest_binding | Идентификатор разрешённого binding/capability из подписанного Artifact |

Секреты, пароли устройства и произвольные shell/OS-команды в envelope запрещены. Протокольный адрес и допустимый тип операции разрешаются из подписанного manifest и проверенной конфигурации Driver Instance, а не принимаются от UI/AI.

## 4. State machine и семантика подтверждений

Минимальные состояния:

`REQUESTED → LEASED → ARBITRATED → VALIDATED → DISPATCHED → DEVICE_ACKED`

Завершающие состояния:
- `READBACK_CONFIRMED` — отдельное новое полевое наблюдение совпало с целью в заданном окне и имеет допустимые quality/freshness;
- `DEVICE_REJECTED` — устройство/протокол отклонили запись;
- `READBACK_MISMATCH` — валидное readback не совпало с целью;
- `EXPIRED` — deadline истёк до dispatch;
- `CANCELLED` — отмена подтверждена до dispatch либо Worker подтвердил безопасное прекращение операции;
- `OUTCOME_UNKNOWN` — команда могла быть исполнена, но подтверждение потеряно/истёк timeout; запрещён автоматический слепой повтор;
- `DENIED_LEASE`, `DENIED_ARBITRATION`, `DENIED_VALIDATION` — отказ до dispatch.

Правила:
1. HTTP/API acceptance или запись в локальную очередь не означает DEVICE_ACK.
2. DEVICE_ACK означает только результат протокольной write-транзакции, не физический readback.
3. DEVICE_NACK содержит ограниченный машинный код и безопасную диагностику, без секретов.
4. Readback должен быть новым sample с sequence больше последнего принятого до dispatch, правильными Source ID/Generation, quality и freshness.
5. Повторный sample, старое значение, cache hit или локальное echo не подтверждают команду.
6. При потере связи после dispatch Runtime выбирает `OUTCOME_UNKNOWN`, если протокол не позволяет доказать, что запись не дошла. Идемпотентность и retry определяются отдельно для каждой операции/протокола.
7. Отзыв Lease блокирует новые dispatch. Уже отправленная команда не считается отменённой автоматически; дальнейшее поведение зависит от протокольной возможности cancel и safety policy.
8. Никакой state transition не может перескочить через LEASE/ARB/VALID.

## 5. Lease, arbitration и safety validation

- Lease ограничен principal, Station, equipment/point scope, разрешёнными операциями, временем и политикой риска. Отзыв и истечение действуют fail-closed.
- Arbitration ведёт единственный Command Engine для активной Generation/Epoch. Приоритеты и вытеснение определяются централизованной политикой, а не значением из запроса.
- Новая Generation/Epoch ограждает старые сессии. Старый Worker не может исполнить команду после fencing, даже если его процесс ещё жив.
- Проверяются качество и возраст каждого safety-relevant входа; `GOOD` не означает автоматически безопасное значение.
- Interlock/permissive evaluation выполняется в Rust Runtime по актуальным canonical points и утверждённой логике. Отсутствующее, stale, uncertain, bad или comm-lost значение приводит к отказу, если явно утверждённая safety policy не говорит иначе.
- Смена режима, ручной override, локальная панель и конкурирующий контроллер входят в arbitration/ownership model; нельзя считать, что все источники команд находятся в одном UI.
- Для критичных операций требуется step-up authorization/MFA, подтверждение причины, audit и при необходимости двухэтапное подтверждение по отдельной политике.

## 6. Таймауты, повтор и отказоустойчивость

- Deadline распространяется от Command Engine до Worker; каждый этап имеет ограниченный timeout.
- Очередь команд ограничена по count и bytes; backpressure не блокирует FBD, telemetry, alarms или watchdog.
- Command ID/idempotency key сохраняются при reconnect и рестарте Runtime в соответствии с durable command journal policy.
- Worker restart, session loss, generation mismatch, expired lease, quarantine или потеря Artifact binding блокируют dispatch.
- Неизвестный результат после отправки не повторяется автоматически, пока протокол/операция не доказали безопасную идемпотентность.
- Command Engine HA использует fencing epoch и single-writer ownership для конкретного command scope. Hot reserve не может независимо dispatch-ить команды до получения нового активного epoch.
- Audit фиксирует requester, lease, scope, target, requested value, arbitration outcome, interlock evidence references, Artifact/Generation, dispatch result, DEVICE_ACK/NACK и отдельный readback result.

## 7. Протокольные адаптеры: BACnet и Modbus

Первые adapters реализуют типизированные операции, разрешённые manifest:
- BACnet/IP: write property/priority-array operation с явно заданными object/property/index, datatype, priority и protocol result. BACnet priority arbitration и relinquish semantics должны быть явно представлены; нельзя превращать protocol priority в обход AVIC arbitration.
- Modbus TCP/RTU: разрешённые write coil/register operations с unit ID, function code, address, datatype/word order и range constraints из manifest. Произвольный address/function code от UI/AI запрещён.

Для обоих:
- отдельный response deadline;
- protocol exception/negative response маппится в DEVICE_NACK;
- timeout после потенциальной отправки — OUTCOME_UNKNOWN, если нельзя доказать отсутствие записи;
- readback — отдельное чтение/telemetry observation; write response не подменяет readback;
- конфигурация адреса/типа/priority входит в подписанный Artifact и проверяется на этапе stage/activate.

## 8. Security и transport

Command Channel использует отдельный versioned framing namespace (не переиспользует Worker Data Plane v1 telemetry ACK/NACK). Транспорт — аутентифицированный локальный IPC с OS peer identity/ACL и привязкой к trusted Worker Registry, активной session, Station, Worker ID, Artifact и Generation.

Обязательные свойства:
- mutual peer binding по process identity/session token, а не доверие к worker_id из frame;
- bounded frame size, byte budget, command-rate budget, read/write deadlines;
- строгая проверка версии, kind, полей, enum, диапазонов и неизвестных полей;
- replay/dedup защита по command_id/idempotency_key и fencing epoch;
- response correlation и запрет ответа от другой Worker session;
- никакого fallback на Python, Host Control или прямой PointStore;
- ключи/секреты не находятся в логах, дампах, сообщениях об ошибке или AI context.

## 9. Acceptance Gate — физический write остаётся отключённым до прохождения

Обязательные тесты для каждого C Worker и каждого поддерживаемого профиля:

1. Lease отсутствует/истёк/отозван/чужой scope → DENIED_LEASE, ни одного байта field-write.
2. Потеря arbitration/ownership и конкурирующие приоритеты → правильный победитель, один владелец.
3. Interlock false, missing, stale, uncertain, bad, comm-lost → DENIED_VALIDATION.
4. Неверные datatype/range/unit/operation/address/binding → reject до dispatch.
5. Старая Generation/Epoch, старый session, quarantined Worker → reject и fencing.
6. Duplicate/replay command ID → одна протокольная операция максимум.
7. Worker crash до dispatch, во время записи и после ответа → корректное разделение NOT_SENT / DEVICE_ACKED / OUTCOME_UNKNOWN.
8. DEVICE_ACK без readback → команда остаётся не подтверждённой физически.
9. Readback старый, duplicate, stale, bad quality или неверный source → не READBACK_CONFIRMED.
10. Новый независимый GOOD readback совпадает с целью → READBACK_CONFIRMED.
11. Timeout, cancel, retry и reconnect — bounded, без слепого повторения потенциально выполненной команды.
12. Перегрузка command lane не задерживает FBD scans, telemetry ingress, alarm processing и watchdog.
13. Windows и Linux acceptance, включая реальный C Worker transport и peer identity.
14. Hardware-in-the-loop для BACnet/IP и Modbus TCP/RTU с проверкой физического readback.
15. Audit trail и restart recovery сохраняют различие всех стадий и не создают ложного подтверждения.

До прохождения всех применимых тестов соответствующий Worker capability `physical_write` должен оставаться недоступным для production activation. Simulation-only остаётся единственным разрешённым режимом.

## 10. Последовательность реализации

1. Rust Command Engine core: typed request, state machine, Lease/ARB/VALID, durable journal, audit, deterministic tests.
2. Worker Command Channel framing/codec: отдельный magic/version, Rust + C golden vectors, bounded parser.
3. Authenticated Windows Named Pipe и Linux UDS session integration с process identity и generation fencing.
4. BACnet/IP typed write adapter и response mapping; затем Modbus TCP/RTU.
5. Независимый readback matching через Point Runtime; timeout/unknown outcomes.
6. Hardware acceptance и production capability gate.
7. Только после этого подключение Workbench/FBD/API/AI как разных источников одного и того же typed command API.

**Не является реализованной функциональностью:** данный ADR фиксирует целевой контракт и критерии приёмки. Наличие документа, SIMULATION_ONLY Command Manager или telemetry ACK не означает готовность физического управления.

## Implementation slice — command completion evidence

В `rust/avic-system-runtime/src/command_admission.rs` добавлен изолированный `CommandCompletionTracker` с unit tests. Он фиксирует различие `DEVICE_ACK` / `DEVICE_NACK` и независимого readback, принимает только sample с точным Source ID, ожидаемой Generation, sequence выше baseline, GOOD quality и fresh=true; числовое значение сверяется с заданным tolerance. Несовпадение становится `READBACK_MISMATCH`; timeout после dispatch может быть отмечен `OUTCOME_UNKNOWN`.

**Ограничение:** это пока чистая тестируемая state-machine primitive. Она не подключена к production Command Gateway, authenticated command channel, BACnet WriteProperty или Modbus FC05/06/15/16, не вызывает Worker и не изменяет Point Runtime. Поэтому это не production dispatch, не двунаправленный E2E и не основание включать физическую запись или повышать readiness. Следующий обязательный этап — подключение tracker к единому Runtime-owned command lifecycle и отдельному bounded command channel с correlation ID, session/Artifact/Generation fencing.


## Implementation slice — lease binding and replay fence

В `rust/avic-system-runtime/src/command_channel.rs` trusted binding теперь включает точный `lease_id`; команда с иным Lease отклоняется до dispatch. Добавлен `CommandReplayGuard`: Command ID резервируется до записи байтов в транспорт, повторный ID отклоняется, при исчерпании лимита 4096 резервирований guard fail-closed без вытеснения старых ID. Резервирование не снимается при timeout или неопределённом результате, чтобы не допустить слепой повтор физической операции.

**Ограничение:** guard пока является отдельной тестируемой primitive и не связан с production Lease Manager, durable journal или OS command endpoints. Перезапуск процесса создаёт новый in-memory guard; устойчивость replay protection между перезапусками должна обеспечиваться Runtime-owned durable command ledger до включения физической записи.


## Durable command reservation ledger — implemented slice

Добавлен `rust/avic-system-runtime/src/command_ledger.rs` и экспорт `command_ledger` из Runtime crate. `CommandLedgerStore` открывает абсолютный Host-configured путь, берёт exclusive file lock, проверяет regular file и Station ID, ограничивает журнал 64 MiB / 1 000 000 записей, хранит записи append-only с SHA-256 checksum и вызывает `sync_all` до возврата успешного reservation. Каждая запись фиксирует Station, Command ID, Correlation ID, Worker, Driver Instance, Artifact, Lease, Generation и Fencing Epoch. Повтор любого Command ID или Correlation ID после перезапуска блокируется. Незавершённый хвост последней записи обрезается; повреждённая завершённая запись, несовпадение Station или невозможность lock приводят к fail-closed. Ошибка append/sync отравляет handle до reopen/recovery.

Unit tests добавлены на restart/replay, duplicate correlation, exclusive lock и Station binding, truncated tail recovery и expired deadline. Эти тесты ещё требуют CI-подтверждения на Linux и Windows.

**Ограничение:** ledger пока отдельная persistence primitive. Он ещё не подключён к production Command Engine/Lease Manager/IPC dispatcher и не заменяет in-memory replay guard в фактическом dispatch path. Durable reservation сам по себе не даёт разрешения на физическую запись. Для полного acceptance нужны Linux/Windows recovery tests, fault injection вокруг write/sync, и wiring в Station Runtime до любых байтов транспорта.


## Station Runtime ownership of durable reservation

`StationRuntime` now owns an optional `CommandLedgerStore`. Host startup must attach it using a trusted absolute state path while the Runtime is `Prepared`; attachment recovers and locks the Station-specific journal before `start()`. The only Runtime API for dispatch reservation is `reserve_command_before_dispatch`: it rejects non-Running Runtime, Station mismatch and Generation mismatch, then validates the full `TrustedCommandBinding` and command deadline and performs append + `sync_all`. The caller may not send command bytes until this method returns a durable sequence. Duplicate Command ID / Correlation ID are rejected from recovered state as well as current process state.

The Runtime API is a durable admission boundary, **not yet the complete production dispatch integration**: there is no authenticated command socket/pipe in this change, no C Worker command receiver, and no production caller currently couples this reservation to actual transport writes. The caller must treat a timeout or connection loss after reservation as ambiguous and must never auto-retry the physical operation. The ledger currently records reservations, not terminal ACK/NACK/readback transitions; physical write remains disabled.


## Linux command transport slice

Добавлен Linux-only `command_uds.rs`: отдельный от telemetry UDS и Host Control socket endpoint. Он привязывается к абсолютному пути в закрытом каталоге Host, фиксирует inode identity сокета, принимает только соединение с точными PID/UID/GID, сверяет PID/start-token/executable SHA-256 через Supervisor process identity и повторяет проверку после получения kernel peer credentials. Командный кадр проверяется по полному Worker/Driver/Station/Artifact/Lease/Generation/Fencing Epoch binding и deadline; ответ принимается только при совпадении Correlation ID, Worker ID и Generation. Endpoint ограничивает I/O timeout и проверяет deadline повторно до отправки и после ответа.

Внутренний `dispatch_from_runtime` сначала требует совпадающий `AdmittedCommand`, затем вызывает `StationRuntime::reserve_command_before_dispatch` (durable append + sync) и только после успешного резервирования использует транспорт. Метод оставлен `pub(crate)`: публичного API для физической записи нет, пока не завершены полноценная production-интеграция LEASE → ARB → VALID, Windows Named Pipe, C Worker receiver, command result/readback journal и simulator E2E. Потеря соединения после reservation оставляет ID занятым; автоматического повтора нет.

**Платформенная граница:** Linux Host-side UDS endpoint — кодовый срез, ожидающий exact-HEAD Linux/Windows CI и интеграцию C Worker. Windows Named Pipe command endpoint ещё не реализован. Ни одна физическая запись не разрешена.
