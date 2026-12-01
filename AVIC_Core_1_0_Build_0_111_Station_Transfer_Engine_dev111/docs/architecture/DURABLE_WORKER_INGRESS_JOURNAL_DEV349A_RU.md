# DEV349A — Durable Worker Ingress Journal and Receipt Contract

Дата: 01.12.2026  
Статус: Draft architecture contract; implementation not started  
База: DEV348I / PR #95  
Нормативная основа: ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md, sections 4, 6, 9, 10, 13, 14.7.

## 1. Назначение и границы

DEV349A определяет crash-safe persistence для telemetry ingress и sequence state Rust Station Runtime.

Журнал принадлежит Station Runtime конкретной Station. Он не принадлежит Python Core, Rust Supervisor или C Worker. Supervisor остаётся владельцем process lifecycle/watchdog; он не принимает telemetry и не является WAL broker.

Scope:
- Worker Data Plane telemetry batch acceptance;
- durable frame receipt/idempotency;
- Point Sequence cursor state;
- Worker frame sequence state;
- bounded WAL, checkpoint, replay and corruption handling.

Не scope:
- Command Engine/OWN command journal и физические команды (отдельный contract);
- FBD stateful block persistence;
- Alarm/Historian general-purpose storage;
- Site HA replication/witness;
- универсальная база данных или сетевой storage service.

## 2. Совместимость ACK: v1.0 нельзя переопределять

Текущий Worker Data Plane v1.0 ACK имеет ровно такую семантику: полный TELEMETRY_BATCH помещён в bounded in-memory Worker ingress lane, а frame sequence принят/зафиксирован в текущем процессе. Это **не durable receipt** и не переживает power loss/restart.

Нельзя молча изменить смысл v1.0 ACK. Новая гарантия требует явно согласованного расширения протокола:
- v1.0 ACK остаётся VOLATILE_ACCEPTED;
- будущий согласованный minor/version добавляет receipt durability level и durable commit index;
- DURABLE_ACK отправляется только после записи batch transaction в WAL и успешного OS flush;
- при политике RequiredDurable Worker не имеет права трактовать VOLATILE_ACCEPTED как окончательное подтверждение и обязан хранить batch до DURABLE_ACK;
- старый Worker без поддержки durable receipt не может быть допущен к RequiredDurable профилю.

Wire message kind и точные ACK/NACK payload fields не выбираются этим документом: сначала нужен отдельный совместимый wire schema review. Не назначать новый frame kind без изменения и тестов Rust/C golden vectors.

## 3. Idempotency key и batch atomicity

Stable batch identity:
(station_id, worker_id, station_generation, worker_frame_sequence).

Correlation ID не является idempotency key: он может измениться при retry. Payload digest привязывает ключ к конкретному содержимому:
- тот же identity + тот же digest → idempotent retry; возвращается тот же durable receipt/commit index;
- тот же identity + другой digest → protocol violation; не перезаписывать ранее committed batch, изолировать Worker session и сохранить diagnostic;
- неизвестный sequence ниже committed high-water mark → stale/replay rejection, не считать новым batch.

Один TELEMETRY_BATCH — одна атомарная ingress transaction. Все point samples в batch проходят decode, schema, binding, Generation, per-point sequence, class/quality validation до commit. Нельзя ACK-нуть часть batch или обновить часть Point cursors.

Transaction включает:
- station/artifact identity и Generation;
- authenticated Worker ID/session identity;
- frame sequence + idempotency key + payload digest;
- полный исходный payload или эквивалентный versioned replay-safe representation;
- все Point sequence cursor updates, принятые этим batch;
- durable journal commit index и receipt metadata.

Точная serialization representation должна иметь version и digest. Нельзя полагаться на недокументированный Rust struct memory layout.

## 4. Durable ACK ordering

Обязательный порядок:
1. Аутентифицировать Worker OS peer/session и сопоставить trusted Registry binding.
2. Проверить protocol frame, payload size, rate/budgets, schema, Artifact/Generation fencing.
3. Полностью декодировать и валидировать batch, включая все Point IDs и sequence semantics.
4. Проверить idempotency key и существующий durable receipt.
5. Сформировать bounded journal transaction; не изменять canonical Point state или sequence cursors до durable commit.
6. Append record в WAL и выполнить configured durable flush (sync_data/эквивалент с подтверждённой Windows/Linux семантикой).
7. Только после успешного flush атомарно опубликовать commit в in-memory Point/Sequence state и выдать DURABLE_ACK с receipt/commit index.
8. Если ACK потерян, Worker повторяет тот же idempotency key; Runtime возвращает уже существующий receipt без повторного применения batch.

Для throughput разрешён bounded group commit: фиксированные max items/bytes и max delay, но все включённые batches получают DURABLE_ACK только после одного успешного flush. Границы должны быть конфигурируемы и измерены; нельзя обещать одновременно абсолютную durability, нулевую задержку и отсутствие ожидания.

## 5. WAL record framing и integrity

Будущий binary record format обязан иметь:
- фиксированный magic и format version;
- bounded header length / record length до allocation;
- монотонный journal commit index;
- Station/Generation scope;
- bounded metadata lengths;
- payload length и payload digest;
- checksum/digest всего record envelope;
- однозначную endian specification;
- неизвестная major version / flags → fail closed.

SHA-256 доступен в текущем Rust crate и может применяться как integrity digest; окончательный алгоритм/format фиксируется отдельной ADR/contract и cross-platform golden vectors. Checksum не заменяет filesystem durability и не защищает от злонамеренного владельца диска без подписи/ключевой модели.

## 6. Recovery, torn tail и corruption

Startup recovery:
1. Получить exclusive single-writer lock для Station journal.
2. Проверить journal header, Station ID, format version, active Artifact ID/digest и Generation.
3. Последовательно сканировать records, проверять bounded lengths, commit index continuity, digest/checksum и record semantics.
4. Восстановить последнюю целую commit boundary, Worker frame receipt index и Point sequence cursors.
5. Replay committed telemetry batches идемпотентно в Point Runtime до разрешения новых DURABLE_ACK.
6. Подтвердить recovery state и только затем открыть durable ingress.

Torn final append:
- если конец файла содержит неполный header/body и нет полного record, truncate только до последней полностью проверенной commit boundary;
- неполная запись никогда не ACK-нута, Worker повторит batch;
- повреждённый полный record, checksum mismatch внутри журнала, index regression/gap или несоответствие Generation — corruption/fault, не пропускать record и не продолжать после него автоматически.

Повреждённый journal должен быть изолирован для диагностики; не «лечить» его молчаливым удалением или пересборкой cursor из свежих значений.

## 7. Checkpoint, compaction и retention

Checkpoint versioned и содержит полный recovery snapshot для своей commit index:
- Station ID, Artifact ID/digest, Manifest identity, Generation;
- Worker frame high-water marks и durable receipt index;
- Point Sequence cursors и применённые per-point states, необходимые для восстановления;
- canonical point snapshot / quality reason state, если WAL будет compacted;
- snapshot schema, digest/checksum и creation metadata.

Checkpoint write:
- write temp file in same owned directory;
- flush file;
- atomic replace/rename with Windows/Linux-specific durable semantics;
- flush parent directory where platform supports it;
- verify checkpoint after publication before using it as compaction boundary.

WAL segments нельзя удалять до тех пор, пока checkpoint, покрывающий их последний commit index, не стал durable и проверен. Retention ограничен disk budget. При заполнении storage нельзя удалять неcheckpointed data или silently accept new batch.

## 8. Storage failure / backpressure

На disk full, permission error, flush failure, lock conflict, corruption или incompatible schema:
- не выдавать DURABLE_ACK;
- вернуть явный NACK StorageUnavailable/StorageCorrupt/Busy после утверждения wire payload contract;
- сохранить bounded backpressure, не допуская unbounded RAM queue;
- не изменять Point Sequence cursor и canonical state для неподтверждённой transaction;
- не переключаться молча на volatile ACK, если профиль требует durable;
- выдать отдельную Station/Worker storage-health diagnostic;
- control loop/FBD не должен ждать network historian/database, но durable commit boundary обязана быть доказана.

Если WAL storage недоступен, поведение каждой Point Class / Station profile должно быть explicit: reject/backpressure, bounded buffering либо safe degradation. Нельзя автоматически синтезировать GOOD/BAD/COMM_LOST без отдельной Quality policy.

## 9. Clock и freshness recovery

Монотонные ticks нельзя сохранять как абсолютные timestamps и переносить через restart/host. WAL может хранить UTC receive/server timestamps и source timestamps с их quality/basis, но не объявлять их точными monotonic ticks.

После restart:
- monotonic freshness cursors/deadlines не восстанавливаются напрямую;
- EVENT_DRIVEN subscription lease должен быть восстановлен/renewed новой authenticated protocol session;
- PERIODIC/AGGREGATED freshness переоценивается по явной recovery policy; до подтверждённого sample нельзя выдумывать новый receive time;
- ON_CHANGE without reaffirmation не превращается автоматически в CommLost только из-за silence;
- point quality recovery mapping должно быть отдельной versioned policy и не должно повышать stale data до GOOD.

## 10. Process/Worker restart и fencing

- WAL содержит Station Generation и authenticated Worker binding на каждую transaction.
- Worker restart/session rebind не может переиспользовать sequence space в том же Generation, если это не предусмотрено отдельным continuity contract.
- Старый Worker/Generation не может переписать восстановленные cursors.
- New Generation activation должна атомарно связать Artifact/Manifest, Registry, sequence trackers, checkpoint/WAL namespace и Worker session leases.
- Supervisor не становится владельцем WAL или Point state; он сообщает Runtime факт процесса/сессии.

## 11. Security и filesystem

- Station journal находится в private Host-owned directory с проверкой owner/ACL и запретом symlink/reparse substitution.
- Один Station Runtime writer через OS exclusive lock; два активных writer на одном journal запрещены.
- File permissions/ACL не позволяют обычному Worker, Python adapter или unprivileged user менять WAL.
- WAL не содержит секреты driver configuration, credentials, lease tokens или license secrets.
- Журнал может содержать operational telemetry; retention, export и erase policy должны быть заданы отдельно.

## 12. Acceptance matrix (DEV349 implementation)

Обязательные тесты:
- append + flush + reopen + replay;
- process crash before flush, after flush/before ACK, after ACK;
- exact duplicate retry same key/digest;
- same key/different digest;
- frame sequence replay/out-of-order and Generation fence;
- atomic multi-point batch commit (all or none);
- point sequence cursor recovery for MonotonicOnly and ContiguousExpected;
- truncated header/body at tail;
- checksum mismatch in last complete record and in middle;
- commit index gap/regression;
- full disk / quota exceeded / sync failure / permission denied;
- concurrent second writer lock rejection;
- checkpoint temp/replace crash windows and compaction boundary;
- Windows and Linux integration, including file/dir flush behavior;
- bounded memory, bounded queue, group-commit deadline and latency metrics;
- recovery never replays physical commands.

## 13. Implementation staging

- DEV349A: this architecture/contract baseline (current PR).
- DEV349B: WAL record codec, bounded scanner, digest, golden vectors, no filesystem mutation.
- DEV349C: cross-platform single-writer append/flush/recovery and lock tests.
- DEV349D: idempotent durable receipt table + atomic Worker batch commit and sequence cursor recovery.
- DEV349E: versioned checkpoint, atomic replace, compaction/retention.
- DEV349F: OS transport ACK/NACK extension, C SDK retry/receipt retention and end-to-end crash tests.
- Production enablement only after per-driver Admission Gate and field acceptance.

## 14. Non-claims

DEV349A is a contract document only. No WAL, durable ACK, persistence, replay, checkpoint, disk recovery, command journal or production durability is implemented by this PR.
