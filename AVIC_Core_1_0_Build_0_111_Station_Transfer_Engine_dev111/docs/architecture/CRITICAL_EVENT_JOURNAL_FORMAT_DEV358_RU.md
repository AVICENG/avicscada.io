# DEV358 — формат отдельного Critical Event Journal

Статус: **FORMAT DECISION / IMPLEMENTATION NOT STARTED**  
Дата: 2026-12-01  
Основание: DEV356, DEV357.

## 1. Решение

Critical events хранятся в отдельном Station-owned journal file. Существующий telemetry IngressJournal v1 не изменяется и остаётся telemetry-only. Не вводить смешанный event/telemetry WAL, не менять golden vector telemetry и не переиспользовать его record kind 1.

Причины:
- разные retention, quotas, priority и receipt semantics;
- событие не должно быть вытеснено telemetry backlog;
- не требуется миграция или переписывание существующего telemetry WAL;
- отдельное восстановление и dedup critical events;
- отсутствует ложное обещание общего commit order между telemetry и event stream.

Оба журнала принадлежат одному Rust Station Runtime. Rust Supervisor не принимает event payload и не пишет WAL. C Workers не имеют disk persistence.

## 2. File identity и format v1

Зарезервировать namespace:
- file magic: ASCII AVICEVT1 (8 bytes);
- record magic: ASCII AVICEVR1 (8 bytes);
- format major 1, minor 0;
- byte order: big-endian;
- fixed-size header fields; no native C structs, compiler packing or host-endian integers;
- all variable lengths are explicit and checked before allocation;
- unknown major/minor, kind, flags, non-zero reserved bytes, malformed UTF-8 identity, invalid lengths and digest mismatch fail closed.

Event journal has its own file header, commit index, file limits and recovery state. No cross-file commit index is implied.

## 3. File header v1

Fixed 180-byte header:
| Offset | Size | Field |
|---:|---:|---|
| 0 | 8 | AVICEVT1 |
| 8 | 2 | format major = 1 |
| 10 | 2 | format minor = 0 |
| 12 | 2 | header size = 180 |
| 14 | 2 | flags = 0 |
| 16 | 2 | station_id byte length (1..128) |
| 18 | 2 | reserved = 0 |
| 20 | 128 | UTF-8 station_id, zero padded |
| 148 | 32 | SHA-256 of bytes [0..148) |

Station ID is immutable for the life of the file. Artifact ID and Generation are record-scoped. File creation must use trusted Host configuration, absolute path, secure parent directory, restrictive owner-only permissions/DACL, exclusive process lock and no-follow/reparse-point protections appropriate to the OS.

## 4. Record v1

Record kind 1 = CRITICAL_EVENT_BATCH_COMMIT. Header is fixed 160 bytes; trailer is 32-byte SHA-256 record digest.

| Offset | Size | Field |
|---:|---:|---|
| 0 | 8 | AVICEVR1 |
| 8 | 2 | major = 1 |
| 10 | 2 | minor = 0 |
| 12 | 2 | header size = 160 |
| 14 | 2 | kind = 1 |
| 16 | 4 | total record length |
| 20 | 8 | event journal commit index (starts at 1) |
| 28 | 8 | Station Artifact Generation |
| 36 | 8 | Worker event-batch sequence |
| 44 | 8 | transport correlation ID (not an idempotency key) |
| 52 | 2 | station_id length |
| 54 | 2 | artifact_id length |
| 56 | 2 | worker_id length |
| 58 | 2 | session_id length |
| 60 | 2 | source_id length |
| 62 | 2 | source profile ID length |
| 64 | 4 | canonical event batch payload length |
| 68 | 4 | event count |
| 72 | 4 | flags = 0 |
| 76 | 16 | stable batch ID |
| 92 | 32 | SHA-256 of canonical event batch payload |
| 124 | 36 | reserved zero bytes |

Variable section order:
1. station_id
2. artifact_id
3. worker_id
4. session_id
5. source_id
6. source profile ID
7. canonical event batch payload
8. SHA-256 trailer over the entire record except the trailer

Maximums must be compile-time constants and separately checked for each identity, payload, event count and total record size. Recommended initial hard ceilings: payload 1 MiB, record 2 MiB, event count 256, identity strings 128 bytes except worker/session 64 bytes. Runtime configuration may lower, never raise, these hard ceilings.

The canonical event batch payload has its own schema version and contains each event's stable source_event_id (when provided), source sequence, event class, event timestamp/time-quality, 32-byte idempotency key, per-event payload digest, payload length and exact normalized payload bytes. Encoding is deterministic and length-prefixed; no JSON key-order dependency and no native struct serialization.

## 5. Batch atomicity and commit index

One record is one atomic durable batch. The event receipt is returned for all events in the record only after the complete record append and durability barrier succeed. Partial event acceptance within a batch is forbidden.

Commit index is strictly contiguous within the event journal. It is allocated by the single Station Runtime writer, not supplied by C Worker. A failed or ambiguous append poisons the current store handle. The caller must reopen and recover before deciding whether the record committed; it must not blindly allocate a new commit index and append a duplicate.

Recovery:
- validates file header and every complete record;
- verifies record kind/version/flags/lengths/identities/payload digest/trailer digest;
- requires contiguous commit indexes;
- accepts only an incomplete final tail as a torn append candidate;
- fails closed on any complete corrupt record or corruption in the middle;
- truncates only a verified incomplete final tail, then applies the required durability barrier before accepting new writes;
- rebuilds idempotency index from committed event records before opening event admission.

## 6. Idempotency and dedup retention

Per-event idempotency key is SHA-256 over a canonical tuple:
- trusted stable source identity;
- protocol/source profile identifier;
- stable protocol source_event_id, or documented protocol-specific stable event identity.

Do not include session ID, transport correlation ID, reconnect counter or ephemeral Worker PID. Generation is a fencing/admission check, not a key component. The event payload digest is stored separately.

Duplicate rules:
- same key + same payload digest: return existing commit receipt; do not append a second event;
- same key + different payload digest: integrity conflict; quarantine/diagnostic and fail closed;
- no stable source identity: no durable duplicate guarantee; protocol profile must declare this limitation.

Dedup index is rebuilt from committed journal records on recovery. Compaction may remove an event record only after its dedup evidence is retained for the full configured source replay/retention horizon. If the system cannot prove a safe horizon, it must retain the evidence or reject compaction. Memory index size is bounded; oversized recovery must fail closed or use a bounded on-disk index, never silently skip older keys.

## 7. Durability and platform acceptance

Receipt DURABLE_COMMITTED is emitted only after:
1. complete record write;
2. OS-specific durability barrier for file contents and required metadata;
3. successful update of in-memory commit/dedup state.

A plain successful write, transport ACK, volatile enqueue, or sync_data() call by itself is not enough to make a cross-platform power-loss claim.

Implementation must define and test:
- Linux supported filesystems and use of file sync plus parent-directory sync for creation/atomic replacement;
- Windows NTFS behavior using appropriate flush semantics and restrictive DACL;
- storage device write-cache assumptions and deployment requirements;
- disk full, permission loss, short/partial write, flush failure, process termination and restart;
- poisoned handle behavior and recovery before accepting further writes.

If the durability barrier fails, no DURABLE_COMMITTED receipt is sent. A response lost after successful commit is resolved by retrying the exact batch ID/idempotency keys; recovery must return the prior receipt.

## 8. Rotation and compaction

Initial implementation should use one bounded append-only event journal file and fail closed at configured maximum size. Do not add rotation/compaction until record format, recovery and idempotency behavior are accepted.

Future rotation requires a separate manifest/segment protocol with:
- crash-safe segment creation and ordering;
- stable lock ownership across replacement;
- durable manifest update and directory durability;
- contiguous commit-index recovery across segments;
- dedup retention across segment deletion;
- recovery tests at every rename/manifest/flush crash point.

Do not rename an actively locked journal and assume the lock follows the pathname; POSIX locks attach to an inode and Windows semantics differ. The stable lock primitive must be designed before multi-segment rotation.

## 9. Required tests before event lane integration

Codec:
- golden file header and record vectors;
- deterministic encode/decode;
- every offset/length boundary and integer overflow;
- unknown major/minor/kind/flags and non-zero reserved bytes;
- payload digest and whole-record digest tampering;
- malformed UTF-8 and invalid identity;
- event count and payload ceiling.

Store/recovery:
- empty/new file, sequential records, commit-index gap;
- partial header/body only at EOF, corrupt complete record, corrupt middle record;
- append failure before write, after partial write, after full write before durability barrier;
- reopen/recover after ambiguous failure and duplicate retry;
- file size/record count limits, disk full, permissions, lock contention;
- Linux and Windows security/durability tests.

Compatibility:
- existing telemetry IngressJournal golden vector unchanged;
- existing telemetry file header vector unchanged;
- existing telemetry recovery tests unchanged;
- telemetry scanner continues to reject unknown record kinds;
- event journal code does not modify or import telemetry record layout as an event schema.

## 10. DEV359 — scanner, torn-tail recovery и diagnostics

Scanner v1 rules:
- Validate the file header, station identity, every fixed record-header field, all declared lengths, hard ceilings, reserved bytes, record digest, payload digest, per-event schema and contiguous commit index.
- Validate fixed header fields before classifying a body as incomplete. A malformed version/kind/flags/length/commit index is corruption even if EOF occurs before the declared body.
- A short final record header is a recoverable torn tail only when every available byte is a prefix of AVICEVR1.
- A full fixed header with a valid bounded declared length whose body extends beyond EOF is a recoverable torn tail.
- A complete record with bad digest, invalid payload, unknown kind/version, identity mismatch or commit-index gap is corruption and MUST fail closed. Do not truncate it automatically.
- Garbage after the last complete record, including zero-filled preallocation, is not a torn record and fails closed. V1 does not support preallocated files.
- Scanner returns valid_bytes, discarded_tail_bytes, last_commit_index and the validated records. It performs no file mutation.
- File Store alone may truncate exactly discarded_tail_bytes from EOF. It must call the selected file durability barrier after set_len before enabling event admission.
- Exact-prefix partial file-header repair is counted in monotonic diagnostics as recovery_header_rewrite_count. Torn-tail truncation is counted separately as recovery_tail_truncation_count and recovery_tail_truncation_bytes. Corruption is counted as recovery_corruption_count. Do not log event payloads or secrets.
- If truncation or its durability barrier fails, Store stays POISONED and does not issue receipts.
- A corrupt complete record increments recovery_corruption_count and prevents the journal from opening for admission. Preserve the file for forensic inspection; no auto-repair.

The scanner's recoverable condition is intentionally narrower than "checksum mismatch at EOF". A checksum mismatch in a complete record may be post-commit media corruption; truncating it could erase an event for which a durable receipt was already issued.

## 11. DEV359 — file-store commit protocol

Single writer per journal, enforced by an exclusive OS file lock held for the complete lifetime of the open store. A second Station Runtime must fail to open the same journal; no lock stealing or stale-PID heuristic.

Open:
1. Open without following a final-component symlink/reparse point where supported; reject non-regular files and unsafe parent paths.
2. Acquire exclusive lock before reading or mutating.
3. Reject files larger than 64 MiB; no preallocation and no implicit rotation in v1.
4. If empty, create the file header, flush file contents/metadata, then apply the platform-specific parent-directory creation barrier before admission.
5. If existing, scan the entire bounded file, verify Station identity and rebuild commit/dedup state.
6. If scanner reports a provably incomplete tail, truncate exactly to valid_bytes, flush the truncation and only then open admission.
7. Any ambiguous I/O result poisons the handle. Close and reopen through full recovery; never continue by guessing the next index.

Append:
1. Serialize one complete event batch as one record with next contiguous commit index.
2. Enforce max file, record, batch, event count and payload before writing.
3. Seek EOF and append the complete encoded record. No event sub-record is independently committed.
4. Apply File::sync_all() as the file-data/metadata barrier. Platform acceptance must separately validate Linux directory semantics and Windows FlushFileBuffers behavior on supported filesystems/devices.
5. Only after successful barrier update in-memory index and issue DURABLE_COMMITTED.
6. Any write/flush error returns explicit storage-unavailable/unknown-outcome, emits no DURABLE_COMMITTED, marks Store POISONED and requires reopen+scan. A retry may discover that the complete record actually reached disk; idempotency must return its original receipt.

Disk full, quota exceeded, permission loss, partial write, sync failure and lock contention are first-class outcomes, not panic or silent event drop. File size ceiling is a hard stop. Rotation, compaction and segment manifests are out of scope until a separate crash-consistent design is accepted.

## 12. Explicit non-goals

This format does not implement the event lane, Worker Data Plane v2, C event SDK, receipt service, Alarm Engine publication, replay orchestration, or field protocol ACK behavior. No durable event delivery claim is permitted until those layers and all DEV357 gates are implemented and tested.

## 13. DEV360 — стабильная Event Identity для всех C Workers

Event Identity отделяется от Transport/Fencing Identity. Это общий контракт для BACnet/IP, BACnet MS/TP, KNXnet/IP, MQTT, SNMP Trap/Inform и последующих event-capable Workers.

Стабильная идентичность:
- `source_id` — постоянный ID логического источника, назначенный в Station configuration (opaque stable identifier). Он не выводится из PID, адреса сокета, worker_id, session_id или generation. Смена IP/порта/Worker process не должна сама по себе менять source_id.
- `point_id` — постоянный Station Point ID, назначенный конфигурацией. Он связывает событие с конкретной точкой/объектом; протокольный адрес может храниться как source metadata, но не подменяет Point ID.
- `event_identity` — протокольный event identifier, если протокол гарантирует его уникальность и повторное предъявление; иначе source_sequence только при документированной стабильности и монотонности в пределах source_id. Область уникальности (boot/session/epoch/source) должна быть частью protocol profile.
- `idempotency_key = SHA-256(domain_separator || source_id || point_id || identity_kind || stable_event_identity)`. Все поля кодируются однозначно (length-prefixed canonical bytes); payload digest хранится отдельно и не входит в identity key.

Не включать в Event Identity:
- Worker ID, PID, session ID, generation, epoch, reconnect counter, receive timestamp, local arrival order.
Эти поля остаются transport provenance и admission fencing.

Правила адаптера:
1. Rust Station Runtime проверяет актуальные Worker/session/generation/epoch до передачи события в event journal.
2. C Worker передаёт протокольные поля и provenance, но не назначает произвольный стабильный ключ, которому Runtime доверяет без проверки.
3. Для каждого протокола фиксируется профиль стабильности event ID / source sequence и правила смены boot-id/sequence wrap.
4. Если источник не предоставляет устойчивую идентичность, адаптер не должен подменять её временем приёма или хэшем изменяемого payload. Такой профиль явно маркируется как не обеспечивающий replay-safe at-most-once для повторов после потери состояния источника.
5. Один ключ + тот же payload digest возвращает прежний committed receipt; тот же ключ + другой digest — конфликт целостности и fail closed.
6. При достижении dedup memory/index budget нельзя вытеснять ключи внутри Replay Horizon. Admission новых событий останавливается с `DedupCapacityExhausted`, пока не будет доказано безопасное продвижение watermark/retention или расширен durable index.

Generation/session/worker_id применяются до дедупликации как fencing/admission, но не участвуют в хэше. Старый fenced Worker не может получить receipt или записать событие, даже если предъявляет известный ключ.

Протокольная матрица стабильности должна быть заполнена до включения durable event profile:
- BACnet confirmed event/notification: подтвердить стабильные идентификаторы объекта/уведомления и поведение повторной передачи на конкретном стеке; APDU invoke-id сам по себе не считается долговременным event ID.
- BACnet MS/TP: те же event semantics, плюс подтверждение влияния token/service timing; MAC и invoke-id не являются сами по себе глобально стабильной event identity.
- KNXnet/IP: routing sequence/tunnel sequence — transport sequence, не durable event ID; event identity строится из Station source + point + прикладной идентичности telegram/состояния по утверждённой DPT/profile policy.
- MQTT: broker packet identifier и QoS handshake ID — session-scoped; предпочтителен стабильный application event ID в payload/заголовке. Без него профиль ограничен.
- SNMP Trap/Inform: request-id и transport endpoint не являются долговременным event ID; требуется MIB/profile mapping и source-specific identity, иначе replay-safe guarantee не заявляется.

Ни один C Worker не должен самостоятельно обещать `DURABLE_COMMITTED`. Этот receipt выдаёт только Rust Station Runtime после journal durability barrier и успешного dedup commit.
