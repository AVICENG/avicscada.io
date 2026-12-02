# DEV357 — проектирование durable critical-event ingress и event receipt

Статус: **ARCHITECTURE DECISION / IMPLEMENTATION NOT STARTED**  
Дата: 2026-12-01  
База: DEV356, Worker Data Plane v1, DEV349A–DEV349D2.

Документ фиксирует безопасный следующий шаг. Он не объявляет durable event delivery реализованной. Сначала закрываются формат, восстановление, дедупликация, receipt и отказные сценарии; затем начинается wire/runtime implementation.

## 1. Фактическое состояние исходников на DEV356

Проверено в rust/avic-system-runtime:

- worker_contract.rs: протокол major 1 / minor 0; допустимы Hello, Ready, TelemetryBatch, Ack, Nack. Неизвестный kind и неподдерживаемый minor отклоняются.
- worker_payload.rs: реализован decoder telemetry batch; отдельного critical-event payload decoder нет.
- worker_ingress.rs: bounded per-Worker telemetry lanes, round-robin, session/epoch binding, bounded in-memory quarantine. Event lane и event quota отсутствуют.
- ingress_journal.rs: RECORD_KIND_TELEMETRY_BATCH_COMMIT = 1; codec и scanner принимают только этот kind. DurableIngressRecord не содержит event identity/idempotency metadata.
- ingress_journal_store.rs: station-owned file store, exclusive lock, bounded file/record limits, append + sync_data(), recovery и fail-closed poison on append error. Это low-level persistence, а не receipt/ACK service.
- station_runtime_node.rs: текущий transport service подключает Worker Data Plane к telemetry ingress; отдельного event receipt flow нет.

Следствие: DEV356 пока нормативная политика. Нельзя утверждать, что event lane, durable event receipt, event replay или event dedup уже существуют. Нельзя переиспользовать telemetry journal record как готовую event запись.

## 2. Нормативное разделение путей

1. C Worker stateless относительно долговременного хранения: только bounded volatile RAM; никакого disk WAL/spool.
2. Rust Station Runtime владеет telemetry ingress, critical-event ingress, durable journal, replay и receipt.
3. Rust Supervisor владеет process lifecycle/identity/fencing; он не маршрутизирует event payload и не подтверждает WAL commit.
4. Python Core получает обработанные события через control/integration plane; он не принимает protocol event frames напрямую.
5. Telemetry и critical events имеют независимые per-Worker и Station-wide item+byte quotas, admission decisions, counters и service budgets. Общая физическая память всё равно ограничена общим station-wide memory ceiling.
6. Fair scheduler резервирует service share обоим классам; bounded latency не обещается без измеренного worst-case budget.

## 3. Wire contract: не расширять v1 незаметно

Worker Data Plane v1 остаётся telemetry-only:
- ACK = TRANSPORT_ACK (admission в bounded ingress);
- NACK = отказ admission/validation;
- v1 ACK никогда не означает WAL commit.

Для critical events вводится отдельный versioned Worker Data Plane v2 contract с capability negotiation до разрешения event publication. Не добавлять event kind в v1 без явной миграции: текущие v1 клиенты/серверы отклоняют неизвестные kinds и minor versions.

v2 должен иметь:
- явную capability critical-event-ingress-v1;
- отдельные EventBatch и EventReceipt message kinds;
- schema version и строгую валидацию неизвестных полей;
- bounded frame/batch item/byte limits;
- correlation ID, station/artifact generation, Worker/session identity и sequence;
- отдельные event IDs и idempotency metadata;
- явно определённую telemetry mapping без смешения receipt semantics.

v1 Worker не получает event capability и не может отправить critical event через telemetry batch. Переход на v2 — миграционный gate; одновременно двух владельцев одного Worker запускать нельзя.

## 4. Event identity и идемпотентность

Каждое событие несёт:
- source_id, назначенный trusted Station binding, а не принятый как авторитет из payload;
- source_event_id — стабильный идентификатор источника, если протокол его предоставляет;
- event_sequence — монотонную последовательность в документированной области источника;
- event_class и schema_version;
- исходную временную метку и качество времени, если доступны;
- исходный payload и digest;
- Worker/session/generation для fencing и аудита.

Idempotency key детерминированно строится из trusted source identity + protocol-specific stable source event identity. Session ID и ephemeral connection correlation не входят в ключ: reconnect не должен создавать новое событие. Generation проверяется как admission/fencing condition, но не должна случайно менять ключ одного и того же source event.

Повтор с тем же idempotency key и тем же payload digest возвращает прежний durable receipt и не создаёт вторую event/alarm запись. Тот же ключ с иным digest — integrity conflict: fail closed, quarantine/diagnostic, без успешного duplicate ACK.

Если протокол не предоставляет стабильного source event ID/sequence, допускается только ограниченная protocol-specific deduplication window по документированным полям. В таком режиме нельзя обещать exactly-once; reliability profile прямо указывает остаточный риск дублей/потерь.

## 5. WAL ownership: сохранить telemetry v1 и изолировать critical events

Текущий IngressJournal codec/store — telemetry-only record kind 1. Его golden vector, file header, recovery и unknown-kind fail-closed поведение являются существующим контрактом. Нельзя переинтерпретировать старые записи или расширять этот WAL незаметным новым kind.

DEV358 уточняет безопасный выбор: **critical events получают отдельный Station-owned Critical Event Journal file и собственный versioned format**, а существующий telemetry WAL v1 остаётся неизменным. Это решение:
- не смешивает разные гарантии и квоты в одном файле;
- не требует мигрировать/переписывать уже существующий telemetry WAL;
- не ломает telemetry WAL golden vector и recovery;
- даёт event journal собственные commit index, limits, retention, recovery и dedup index;
- не создаёт фиктивного глобального порядка между telemetry и events. Порядок задаётся source event identity/sequence/timestamps, а не общим commit index двух файлов.

Critical Event Journal должен иметь отдельные file magic, format major/minor, header, record kind/schema, bounded sizes, payload digest и record digest. Reader принимает только известные версии/kinds и fail closed на неизвестных/повреждённых записях. Формат определяется до кода в DEV358.

Каждая event record хранит station/artifact/generation, trusted source/worker, protocol event identity, event sequence, idempotency key, payload digest и точный payload. Batch имеет атомарную границу: все события batch восстанавливаются как committed либо весь batch считается не committed. Event journal commit index строго монотонен внутри event journal; receipt ссылается на него и event identity.

DURABLE_COMMITTED выдаётся только после успешного append + выбранной платформенной durability barrier. Ошибка write/sync/flush/rotation переводит event store в fail-closed poisoned state; до reopen+recovery durable receipt не выдаётся. Текущий telemetry sync_data() нельзя автоматически объявлять доказательством полной power-loss durability для всех целевых файловых систем/Windows.

Ограничить event WAL bytes, records, payload, batch и retention; при заполнении диска event admission прекращается с явным NACK/diagnostic. Compaction/checkpoint не удаляет idempotency evidence раньше согласованного retention horizon. Recovery восстанавливает event commit index и dedup state.

Не объединять event commit с Alarm DB write под ложной транзакционной гарантией. WAL commit означает durable ingress receipt; последующая публикация в Alarm/Event Engine должна быть replayable и идемпотентной по event ID. Для end-to-end однократного эффекта downstream consumer обязан иметь durable inbox/dedup transaction или эквивалент.

## 6. Receipt state machine

Разрешённые состояния:
1. RECEIVED — frame прошёл transport/auth/schema validation; это не receipt для Worker.
2. VOLATILE_ACCEPTED — весь batch принят в отдельную bounded event RAM lane; потеря при падении Host возможна.
3. DURABLE_COMMITTED — event batch WAL commit завершён; возвращаются commit index, event IDs/idempotency keys и payload digests.
4. PUBLISHED — downstream Station event/alarm consumer подтвердил durable idempotent acceptance; отдельное состояние, не подменяет DURABLE_COMMITTED.

Запрещено:
- выдавать DURABLE_COMMITTED при enqueue в RAM;
- выдавать его при записи в page cache до требуемой durability barrier;
- использовать TRANSPORT_ACK как event receipt;
- выдавать PUBLISHED на основании WAL commit без downstream acceptance;
- трактовать protocol-level ACK источнику как durable receipt, если timing profile допускает только volatile acceptance.

Если протокол требует ранний ACK, receipt profile явно указывает VOLATILE_ACCEPTED; после crash возможна потеря и должна фиксироваться recovery diagnostic. Если источник поддерживает replay, Station Runtime запрашивает replay по protocol-specific cursor после восстановления. Если replay не поддерживается, гарантировать отсутствие потерь нельзя.

## 7. Backpressure, fairness и shutdown

- Event admission атомарный all-or-nothing для одного batch; частичное принятие запрещено, если протокол не описывает per-item receipt.
- Ограничения одновременно per Worker и Station-wide: items, bytes, max batch, max payload, max pending age.
- Отдельная event queue и reserved service budget; общая память/CPU остаются под общим hard ceiling.
- Протокольный C loop не ждёт WAL, fsync, Station Runtime или свободного места. Transport enqueue/notify bounded; blocking I/O и retry выполняются вне protocol timing loop.
- При saturation: явный NACK/overflow result и protocol-specific source response. Нельзя silently drop и нельзя бесконечно накапливать volatile events.
- Shutdown: прекратить новый admission, дождаться ограниченного drain deadline, завершить WAL commits; неподтверждённые события остаются unacknowledged/volatile и отражаются в recovery diagnostics. Никакого бесконечного graceful drain.
- Runtime crash/restart: source replay + idempotency key; Worker crash не очищает durable WAL. Supervisor fencing запрещает старому поколению/процессу добавлять новые записи.

## 8. Обязательная реализация по этапам

**DEV358 — WAL format evolution и recovery**
- backward-compatible reader, explicit record kind/version, atomic batch boundary;
- corruption/torn-tail policy, commit index recovery, bounded file rotation/compaction;
- Linux + Windows durability semantics и failure injection.

**DEV359 — event model, identity и dedup index**
- строгий event schema decoder;
- stable source identity and protocol-specific event ID profiles;
- conflict handling, replay after restart, bounded/retained dedup state.

**DEV360 — bounded critical-event ingress**
- per-Worker + station quotas, fair scheduling, saturation, metrics;
- telemetry flood isolation и общий memory ceiling;
- no blocking protocol-loop acceptance.

**DEV361 — v2 wire contract и C SDK**
- capability negotiation, EventBatch/EventReceipt;
- receipt correlation and retry of exact immutable event batch;
- Windows Named Pipe + Linux UDS parity, no v1 ambiguity.

**DEV362 — WAL-backed receipt orchestration**
- VOLATILE_ACCEPTED vs DURABLE_COMMITTED;
- ACK loss before/after WAL sync, duplicate replay, poisoned store;
- durable receipt only after successful commit.

**DEV363 — downstream publication/recovery**
- idempotent Alarm/Event Engine inbox;
- crash points between WAL commit and publish;
- replay and dedup after process/host restart.

## 9. Architecture and acceptance gates

Production event path is blocked until all gates pass:
1. Existing WAL v1 fixtures recover unchanged and old telemetry behavior remains unchanged.
2. New reader rejects unsupported format/kind and corrupt identity/digest; no silent skip.
3. Torn write, disk full, permission loss, partial write, sync failure and poisoned-handle tests.
4. Power-loss/restart recovery on Windows and Linux filesystems; durability barrier proven for supported deployment filesystems.
5. Stable idempotency across reconnect, Worker restart and duplicate retransmission; same key/different digest fails closed.
6. Event queue item+byte saturation per Worker and station-wide; telemetry flood cannot consume event reserve and event flood cannot exceed global memory ceiling.
7. Slow WAL and disk full do not block C protocol timing loops; MS/TP token/service jitter measured under event/telemetry flood.
8. Lost receipt before enqueue, after volatile enqueue, after WAL commit and before response; retries yield exactly one durable event record.
9. VOLATILE_ACCEPTED never becomes DURABLE_COMMITTED after crash without WAL evidence.
10. Downstream replay after WAL commit and before alarm publication is idempotent.
11. v1 Worker cannot send event payload; v2 capability is explicit and fail-closed.
12. Linux UDS and Windows Named Pipe identity/ACL/service-account parity.
13. No C Worker disk persistence; no Python protocol fallback; Supervisor remains lifecycle owner and not payload transit.

## 10. Current readiness statement

На момент DEV357:
- telemetry C↔Rust transport slices exist; telemetry ingress and WAL codec/store foundations exist;
- durable critical-event ingress is NOT IMPLEMENTED;
- event-specific WAL record, event lane, event dedup/recovery, v2 wire contract and durable event receipt are NOT IMPLEMENTED;
- no end-to-end durable event delivery or zero-loss claim is permitted.

Следующий безопасный шаг — DEV358 WAL format evolution design + backward-compatibility tests. До этого не выдавать event receipt и не добавлять event kinds в v1.
