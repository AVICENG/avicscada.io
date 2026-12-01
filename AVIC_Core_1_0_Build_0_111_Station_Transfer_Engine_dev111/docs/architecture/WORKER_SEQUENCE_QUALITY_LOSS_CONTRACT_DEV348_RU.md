# DEV348 — Worker Sequence, Quality и Loss Contract

Дата: 01.12.2026  
Ветка: `runtime/worker-sequence-quality-contract-dev348`  
База: DEV347 (`runtime/worker-ingress-quarantine-dev347`)  
Статус: architecture/design increment; implementation and acceptance not claimed

## 1. Назначение

Определить единую семантику потерь, пропусков последовательности, качества и восстановления для всех Worker — BACnet, Modbus, MQTT, OPC UA, SNMP и будущих драйверов — без нарушения утверждённого разделения Control Plane / Data Plane.

DEV348 не вводит второй Point owner, не переносит telemetry через Supervisor и не добавляет команды в telemetry ingress.

## 2. Нормативная архитектура

Изменение подчиняется:
- `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`;
- `docs/architecture/ARCHITECTURE_CHANGE_GATE_RU.md`;
- `docs/architecture/WORKER_DATA_PLANE_V1_RU.md`;
- `docs/architecture/WORKER_INGRESS_QUARANTINE_DEV347_RU.md`.

Владельцы остаются неизменными:
- Rust Supervisor — lifecycle процесса, watchdog, process heartbeat, restart и fencing;
- Rust Station Runtime — единственный Point/Signal owner, quality acceptance и применение telemetry;
- C Worker — protocol acquisition и корректное отображение качества источника;
- Python AVIC Core — инженерная конфигурация и диагностика, не production point owner.

Supervisor не становится маршрутом telemetry или владельцем Point Quality.

## 3. Два разных sequence domain — запрещено смешивать

### 3.1. Worker frame sequence

Это последовательность кадров одного Worker в рамках одной Generation/session. Она защищает транспортный поток от replay, reorder и обнаруживает пропущенные кадры.

Текущая основа:
- `WorkerSessionGuard` хранит один `last_sequence` на Worker Generation;
- `preview_with_payload` вычисляет `SequenceGap` для пропущенного диапазона;
- duplicate telemetry retry допустим только для последнего принятого кадра при совпадении Worker ID, Generation, Sequence, Correlation ID и SHA-256 payload;
- sequence commit происходит после успешного admission полного batch в bounded ingress;
- при backpressure/NACK sequence не фиксируется, точный исходный кадр может быть повторён;
- stale/replay/out-of-order кадр отклоняется.

Правило DEV348: пропуск frame sequence — channel/Worker-level loss event. Следующий корректный кадр может быть принят, но событие потери должно быть диагностируемым и не должно молча исчезать. Не выполнять бесконечный запрос отсутствующих кадров: транспорт v1 не обещает replay произвольного диапазона.

### 3.2. Point sequence

Это монотонная последовательность конкретной точки в Point/Signal Runtime. Она не равна Worker frame sequence.

Текущая основа:
- Point Runtime отвергает `sequence <= current.sequence`;
- больший sequence принимается;
- отдельного sampling/delivery policy для каждой точки пока нет.

Правило DEV348: нельзя считать разницу Point sequence доказательством потери измерения, пока контракт точки не определяет delivery semantics:
- periodic/sample-every-cycle;
- on-change;
- event-driven;
- polled-on-demand;
- агрегированная/пакетная доставка.

При on-change/event-driven режиме числовой разрыв может быть нормальным. До объявления sampling policy Point Runtime не должен синтезировать loss event по одному только скачку point sequence.

## 4. Quality semantics

Канонические значения остаются:
- `Good` — источник сообщил валидное значение, и все проверки качества/freshness пройдены;
- `Uncertain` — значение присутствует, но источник или адаптер явно сообщает ограниченную достоверность;
- `Bad` — измерение/значение явно недействительно или acquisition завершился ошибкой, для которой протокол определяет invalid;
- `CommLost` — подтверждена потеря коммуникации с источником либо истёк утверждённый freshness deadline для данного класса точки.

Запрещено:
- автоматически менять Quality конкретной точки из-за frame gap, если неизвестно, какие точки были в пропущенном batch;
- автоматически менять все точки Worker на `CommLost` при одном пропущенном frame;
- превращать неизвестный/неразобранный protocol status в `Good`;
- восстанавливать `Good` только по reconnect/heartbeat без нового валидного измерения;
- подменять отсутствие source timestamp временем Host;
- стирать причину деградации при восстановлении.

Quality задаётся на границе протокольного адаптера из документированного статуса источника, затем проверяется Station Runtime. Неизвестные статусы — fail-closed, конкретное отображение определяется per-protocol acceptance vectors, не эвристикой.

## 5. Loss и freshness model

Различать четыре ситуации:

1. **Frame gap:** Worker sequence перескочил; известен диапазон пропущенных кадров, но состав точек неизвестен.
2. **Point sequence stale/replay:** значение не продвигает состояние точки; отклоняется.
3. **Point freshness expired:** последняя точка больше не удовлетворяет настроенному freshness deadline; определяется её sampling policy.
4. **Source communication lost:** драйвер подтвердил отказ/таймаут канала к полевому устройству.

Эти события не взаимозаменяемы и имеют разные диагностические коды.

Freshness deadline нельзя назначать универсально всем точкам. Он должен следовать из Point Class / sampling policy / engineering configuration и включать допустимые интервалы poll, retry и deadband/on-change.

## 6. Восстановление

- Generation увеличивается при новой Worker session после restart/rebind; старые кадры остаются fenced.
- Worker sequence начинается заново только в новой Generation.
- Повтор последнего принятого telemetry frame допускается только при точном совпадении payload fingerprint.
- Повтор ранее принятого, но не последнего кадра — replay/out-of-order, не повторно публиковать.
- После reconnect Quality не становится Good без нового валидного значения.
- Старый snapshot может сохраняться для отображения только вместе с исходным Quality и freshness/age; он не должен выглядеть свежим.
- Ни одна команда управления не повторяется в рамках telemetry recovery. Команды относятся к Command Engine / OWN и имеют отдельные idempotency и verification semantics.

## 7. Диагностика

Минимальные метрики на Worker + Generation:
- last accepted frame sequence;
- frame gap count;
- last missing range;
- replay/out-of-order rejects;
- duplicate exact retries;
- ingress NACK/backpressure;
- last valid telemetry receive time;
- per-point Quality and freshness state;
- source communication state;
- quarantine count/bytes from DEV347.

Диагностика должна быть bounded. В DEV348 допускается in-memory counters/latest event как оперативная телеметрия. Durable event journal, crash recovery и replay — DEV349, не обещать сохранность диагностических событий через рестарт до его реализации.

## 8. Решение DEV348 — Heartbeat ownership и wire contract

**Решение:** Worker Data Plane v1 не передаёт отдельный `HEARTBEAT` frame. Числовой kind `4` зарезервирован и отклоняется как неизвестный/неподдерживаемый тип. Это изменение фиксируется до production acceptance и миграции реальных Workers; оно не меняет номера остальных frame kinds.

Причины:
- Worker Data Plane v1 использует bounded one-frame request/response transport, а не постоянно открытую сессию; отдельный heartbeat frame не даёт надёжной независимой гарантии живости.
- Процессный heartbeat уже принадлежит Rust Supervisor через свой Worker lifecycle control stream (отдельно от Python Core ↔ Supervisor Host Control IPC и Worker Data Plane). Дублирование в Station Runtime создало бы два потенциально расходящихся источника process liveness.
- Состояние Data Plane определяется по аутентифицированным соединениям, успешному приёму telemetry, ошибкам/таймаутам транспорта и per-point freshness policy. Оно не подтверждает жизнь процесса само по себе.
- Point freshness/CommLost остаётся семантикой конкретной точки и её sampling policy, а не глобальным выводом из отсутствия heartbeat frame.

Обязательные границы:
- Rust Supervisor — единственный владелец process heartbeat, process watchdog, restart и lifecycle через отдельный Worker lifecycle control stream; он не смешивается с telemetry Data Plane и Python Host Control IPC.
- Rust Station Runtime — владелец Data Plane ingress и Point/Signal freshness/quality, но не process lifecycle.
- Worker frame sequence v1 относится только к `TELEMETRY_BATCH`.
- HELLO/READY/lifecycle handshakes не должны обходить Supervisor Worker Registry и его lifecycle control authority; их дальнейшее wire usage определяется отдельным версионированным contract.
- Linux UDS и Windows Named Pipe обязаны отклонять kind `4` одинаково до sequence preview/commit и без изменения session state.
- C SDK и Rust decoder обязаны одинаково считать kind `4` unsupported; ACK/NACK, sequence и generation номера других kinds не меняются.

Это окончательное решение для DEV348 v1. Возврат data-channel heartbeat возможен только в следующей версии протокола с отдельной семантикой session liveness, отдельным тестированием и без подмены Supervisor process heartbeat.

## 9. Acceptance vectors — обязательны для каждого драйвера

| Сценарий | Ожидаемое поведение |
|---|---|
| Contiguous frame sequence | Приём, admission, commit |
| Frame gap | Приём текущего валидного кадра + диагностируемый диапазон пропуска |
| Exact retry последнего кадра | ACK без повторного enqueue |
| Same sequence, altered payload | Reject |
| Old sequence / replay | Reject |
| Stale Generation | Reject / fence |
| Ingress full | NACK, sequence не commit, точный retry возможен |
| Point sequence <= current | Reject, не перезаписывать snapshot |
| Point sequence jump, on-change | Приём; не объявлять потерю без другой политики |
| Point sequence jump, periodic | Событие только если contiguous sampling contract явно включён |
| Source invalid status | Не GOOD; mapping по protocol vector |
| Communication lost | CommLost только по подтверждённому source failure / configured timeout |
| Reconnect without valid sample | Не восстанавливать Good |
| First valid sample after reconnect | Восстановление Quality по фактическому quality источника |
| Host/Runtime restart | Никаких claims durable sequence receipt до DEV349 |
| Reserved kind 4 (former HEARTBEAT) | Reject до sequence preview/commit; одинаково Linux UDS / Windows Named Pipe / C SDK |

## 10. Изменяемые / неизменяемые компоненты

Потенциально затрагиваются:
- `worker_session.rs` — gap state/diagnostics;
- Linux UDS и Windows Named Pipe endpoints — единый TELEMETRY_BATCH-only Data Plane v1 contract;
- telemetry decode adapters — quality mapping;
- Point/Signal Runtime — freshness policy only after Point Class contract exists;
- per-driver tests and acceptance vectors.

Не изменяются:
- Supervisor ownership и Host Control IPC;
- разделение Control Plane / Data Plane;
- C Worker → Station Runtime direct data path;
- единственный Point/Signal owner;
- Command Engine / OWN, физические команды и Readback;
- Release/Artifact/Generation activation contract;
- Station Protocol;
- Python production fallback запрещён.

## 11. Вне DEV348

- Durable sequence/ACK receipt, WAL, replay after process restart — DEV349.
- Полный Production Driver Admission и миграция BACnet/Modbus C Workers — отдельный этап после контракта.
- Command Engine / OWN и физические команды.
- FBD scheduler/IR execution.
- Site HA, Witness, fencing физического выхода.
- Production freshness defaults без утверждённых Point Classes и sampling policy.

## 12. Реализованный объём DEV348 и оставшиеся условия

Реализовано в отдельном implementation increment:
- Worker Data Plane v1 не принимает HEARTBEAT; wire kind 4 зарезервирован и отклоняется Rust decoder и C SDK.
- Worker frame sequence v1 относится только к TELEMETRY_BATCH.
- Linux UDS не включает kind 4 в допустимые session frames; Windows Named Pipe использует тот же строгий Rust decoder и принимает только TELEMETRY_BATCH.
- Process heartbeat остаётся исключительно в Supervisor-owned Worker lifecycle control stream, отдельно от Python Host Control IPC и Worker Data Plane. Отсутствие Data Plane telemetry не может самостоятельно перезапустить процесс и не заменяет watchdog.
- C SDK, Rust contract и общая документация синхронизированы; добавлены проверки reserved kind 4.

Остаётся вне этого implementation increment:
1. Полная реализация Quality/Loss Engine и per-point freshness — после утверждения Point Class / sampling policy.
2. Protocol-specific quality mapping и неизвестные status handling — отдельные vectors для каждого драйвера.
3. Durable sequence/ACK receipt, WAL, replay after process restart — DEV349.
4. Production Driver Admission и hardware acceptance — отдельный этап.

Изменения сверены с ADR и не меняют Host Control, Supervisor ownership, Point owner, Command Engine / OWN, Deployment, FBD или Site HA.

**Статус:** DEV348 wire-level Heartbeat inconsistency resolved in code; sequence/quality/loss contract documented. Полная реализация Quality/Loss Engine и production readiness не заявляются.


## DEV348A — bounded frame-gap observability (01.12.2026)

Реализован узкий in-memory increment в `WorkerSessionGuard`:
- На успешном commit нового TELEMETRY_BATCH обновляется bounded generation-scoped snapshot: accepted frame count, frame-gap event count, суммарное число пропущенных frame sequence, last accepted sequence и последний диапазон пропуска.
- Exact duplicate retry не увеличивает счётчики и не создаёт повторный gap event.
- Preview без успешного downstream admission не меняет diagnostics; счётчики меняются только в commit после успешного admission.
- При advance_generation diagnostics сбрасываются и привязываются к новой Generation.
- Диагностика доступна через `WorkerSessionGuard::diagnostics()` и read-only `sequence_diagnostics(worker_id)` на Linux UDS / Windows Named Pipe endpoint manager; хранится только в памяти текущей Worker session.

Ограничения:
- Это не durable journal, WAL, replay или crash recovery.
- Frame gap остаётся Worker/channel-level событием; Point Quality не меняется и состав пропущенных точек не угадывается.
- Нет per-point freshness engine, Point Class policy, source-quality/effective-quality split, event persistence или операторского UI. Snapshot пока является программным диагностическим API; операторская экспозиция/метрики/alerts не реализованы.
- Нет автоматического retry пропущенных frame sequence.

**Статус:** код добавлен; exact-head Linux/Windows Rust, Clippy/rustfmt и AVIC Core CI ожидаются. Production readiness не заявляется.
