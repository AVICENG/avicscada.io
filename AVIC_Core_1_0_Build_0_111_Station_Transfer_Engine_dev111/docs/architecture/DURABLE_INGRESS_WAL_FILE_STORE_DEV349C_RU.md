# DEV349C — Cross-platform Durable Ingress WAL File Store

Дата: 01.12.2026  
Статус: implementation design / acceptance contract  
База: DEV349B / PR #97  
Владелец: Rust Station Runtime

## 1. Цель и границы

DEV349C добавляет файловый слой для уже определённого DEV349B record codec:
- эксклюзивное владение одним Station journal через OS file lock;
- versioned journal file header с привязкой к Station ID;
- bounded streaming recovery scan без чтения всего WAL в RAM;
- безопасное удаление только неполного хвоста после проверки последней полной commit boundary;
- append + OS durable file flush;
- fail-closed состояние после write/flush failure;
- Linux/Windows tests для lock, reopen, torn tail и corruption.

DEV349C не добавляет idempotency table, canonical Point/Sequence publish transaction, durable Worker ACK, C Worker retry, checkpoint/compaction, Site HA или command journal. Durable ACK остаётся запрещённым до DEV349D/F и отдельного wire-contract review.

## 2. Ownership invariants

- WAL file и lock принадлежат одному Rust Station Runtime конкретной Station.
- Rust Supervisor не открывает, не блокирует, не читает и не пишет telemetry WAL; его область — process lifecycle/watchdog.
- C Worker не имеет filesystem path/ACL для WAL и не выбирает commit index.
- Python Core только authoring/configuration plane; Python не становится fallback writer.
- Worker Data Plane v1.0 ACK остаётся VOLATILE_ACCEPTED. Успешный file flush сам по себе не выдаёт ACK и не означает, что Point Runtime state уже опубликован.
- Command Engine/OWN, physical command ACK/readback и command replay не используют этот журнал.

## 3. Journal file header v1.0

Перед первой record хранится фиксированный 180-byte header:

| Offset | Size | Field |
|---:|---:|---|
| 0 | 8 | Magic ASCII `AVICJNL1` |
| 8 | 2 | Format major = 1 |
| 10 | 2 | Format minor = 0 |
| 12 | 2 | Header size = 180 |
| 14 | 2 | Flags = 0 |
| 16 | 2 | Station ID byte length, 1…128 |
| 18 | 2 | Reserved = 0 |
| 20 | 128 | Station ID ASCII, zero-padded |
| 148 | 32 | SHA-256 of bytes 0…147 |

Header is a file-scope identity/version envelope; record-level Artifact ID and Generation remain in each DEV349B record because deployment generation may change over the Station lifetime. Unknown versions/flags, invalid Station ID, non-zero padding or digest mismatch fail closed. A complete invalid header is corruption; it is never silently rewritten.

An incomplete initial header with no complete record can be recovered only as an uncommitted file-creation tail: truncate to zero, sync, and initialize a fresh header under the same exclusive lock. This path must be separately tested and must never be used for a complete but invalid header.

## 4. Open and exclusive writer lock

- Runtime receives a Station-scoped journal path from trusted Host configuration; it must not accept a path supplied by Worker IPC or user telemetry.
- Open the file without following a final symlink/reparse point; reject non-regular files.
- Unix creation permissions are owner-only (0600); existing file owner and mode are checked. Windows requires the pre-provisioned Host-owned directory and restrictive service-account ACL; reparse-point files are rejected.
- Acquire non-blocking OS exclusive lock on the opened journal handle before reading, truncating or writing. Lock conflict returns Busy; no second writer fallback is allowed.
- Lock lifetime is exactly the lifetime of the owning store handle. Process exit releases the OS lock.
- Directory provisioning/ACL hardening is an installer/Host responsibility; the runtime must fail closed if the configured private directory cannot be verified to the supported platform contract.

## 5. Bounded streaming recovery

Recovery reads one fixed header and then one bounded record at a time:
- never allocate from an unvalidated length;
- enforce DEV349B maximum record size before allocation;
- enforce a configured maximum journal byte size and maximum record count;
- validate every complete record, digest and contiguous commit index;
- require every record Station ID to equal the file header Station ID;
- retain only bounded record index metadata; do not retain every payload in memory;
- distinguish EOF at a record boundary, incomplete final header/body, and complete corruption.

For an incomplete final header/body only, truncate to the last complete verified byte boundary and durably sync the truncation before enabling append. A complete malformed record, digest mismatch, wrong Station ID, commit-index gap/regression or unsupported format is corruption: preserve the file unchanged, return a storage fault and do not continue past it.

## 6. Append and durable flush boundary

Append is serialized by the exclusive lock:
1. reject a poisoned store;
2. validate Station ID and exact next commit index;
3. encode the record using DEV349B codec;
4. enforce configured journal byte ceiling before write;
5. append the complete record bytes;
6. call the platform durable file flush (`File::sync_data` or explicitly reviewed platform equivalent);
7. only after successful flush advance the in-memory next commit index and return a low-level append result.

Any write or flush error poisons the live store instance. It must not accept another append or silently fall back to volatile acceptance. Recovery/reopen under a newly acquired exclusive lock is required to determine whether a partial tail exists. A flush error is an unknown durability outcome: no durable receipt or ACK may be issued.

A newly created journal file also requires durable publication of its directory entry using the platform-specific supported operation. Linux parent-directory sync and Windows file/directory flush behavior must be separately verified; unsupported semantics must be reported, not described as durable.

## 7. Size and resource bounds

- Per-record limits remain those in DEV349B.
- Scanner memory is bounded by one record buffer plus a capped index.
- The file byte ceiling is explicit configuration with a hard upper bound; reaching it returns storage backpressure and never deletes uncheckpointed records.
- No unbounded in-memory retry queue is added.
- Group commit is not implemented in DEV349C.

## 8. Failure and recovery rules

- Lock conflict: Busy; no read/write.
- Permission/ACL/reparse violation: fail closed.
- Disk full / short write / flush error: poison handle; no ACK; require reopen/recovery.
- Incomplete final append: truncate only to last verified boundary, then sync.
- Complete corruption in any position: preserve journal and fail closed.
- A record from a different Station: corruption/fencing fault.
- Different Artifact ID/Generation records are retained as metadata; activation/replay authorization is a higher Station Runtime transaction and is not inferred by this file layer.
- No telemetry recovery path may replay physical commands.

## 9. Required acceptance tests

- create new journal, write header, close/reopen and validate identity;
- two concurrent handles: exactly one obtains exclusive lock;
- append multiple records, flush, reopen and recover exact commit index;
- partial header/body at final tail: truncate to last verified boundary and sync;
- complete digest corruption at final record and middle record: fail closed and leave bytes unchanged;
- wrong Station ID / wrong format / invalid header padding: fail closed;
- commit index gap/regression and record-count/byte ceiling;
- disk-full/short-write/flush failure injection: handle becomes poisoned and never reports successful append;
- symlink/reparse substitution and permission/ACL denial;
- Linux and Windows exact-head CI; Windows service identity acceptance remains separate;
- confirm no change to Worker Data Plane v1.0 ACK, Command Engine/OWN, Supervisor process ownership or Python production behavior.

## 10. Non-claims

DEV349C does not establish production durability by unit tests alone. It does not prove controller power-loss behavior, storage hardware cache honesty, OS/filesystem guarantees beyond tested platform contracts, end-to-end durable receipts, Point Runtime atomic publish, C Worker retry, checkpoint/compaction or Site HA. Production enablement remains blocked until DEV349D–F and field acceptance.


## Текущая граница модуля

WAL codec вложен в `station_runtime::ingress_journal`. Это логическое ownership-разделение; оно не означает, что отдельный production Station Runtime process уже запущен или что файловая durability реализована.


## Architecture ownership note

The WAL codec is nested under `station_runtime::ingress_journal`; this is logical Station Runtime ownership and does not prove a separate production Station Runtime process boundary. Rust Supervisor must not open, lock, proxy or own telemetry WAL.

## 11. Фактически реализованный слой DEV349C (01.12.2026)

В `rust/avic-system-runtime/src/ingress_journal_store.rs`, подключённом только как `station_runtime::ingress_journal_store`, добавлена первая реализация file-store:
- эксклюзивный неблокирующий lock через OS file handle;
- Unix: runtime-created WAL открывается через O_NOFOLLOW/O_CLOEXEC с mode 0600; проверяются owner/mode WAL и private parent directory; header sync_all и parent-directory sync_all после создания;
- Windows: runtime открывает только уже существующий Host/installer-preprovisioned WAL через reparse-point handle; reparse file/directory отвергаются, отсутствие файла завершается fail-closed. Runtime не создаёт Windows WAL, пока directory-entry durability не подтверждена;
- Station header записывается и sync_all выполняется до возврата успешного open; для Windows это относится только к предварительно созданной записи каталога;
- последовательный recovery по одному ограниченному record buffer, проверка total length/identity/payload ceiling/flags по полям до выделения record buffer с отдельным негативным тестом;
- проверка Station ID и непрерывного commit index;
- truncate + sync только incomplete final tail; полная corruption оставляет файл неизменным и возвращает ошибку;
- append с лимитами, write + sync_data и poison после write/flush error;
- deterministic test-only fault injection: partial write and sync failure; обе ошибки poison handle, append не возвращает успех, torn tail восстанавливается только до последней проверенной границы;
- tests на create/append/reopen, cross-process exclusive lock и освобождение lock после принудительного завершения writer process, bounded-header parser validation, torn tail, complete corruption at final and middle record, incomplete initial header vs complete invalid header, Station mismatch, foreign-Station append rejection, record-count ceiling, Unix symlink/permissive mode и Windows refusal to runtime-create WAL;
- test-only Windows named-pipe ping fixture isolated to one worker and 10-second timeout; production timeout defaults не менялись.

### Оставшиеся обязательные блокеры

- На commit 0e928f7f5e4c3092561049d9549b27b9386ad341 Rust Supervisor CI прошёл на Linux и Windows: formatting, tests и Clippy PASS (243 Linux tests, 228 Windows tests); Worker Data Plane SDK CI прошёл на Linux/Windows и ASan/UBSan; Architecture Gate PASS. AVIC Core CI оставался pending. Эти результаты относятся к указанному commit, а не к последующим изменениям.
- Windows restrictive service-account ACL verification пока не реализована в runtime. Проверка reparse points не эквивалентна проверке DACL; Host/installer должен обеспечить durable directory-entry publication и restrictive service ACL. Production open на Windows нельзя считать принятым до отдельной ACL реализации и service-identity acceptance.
- Deterministic fault-injection tests для partial write и sync failure реализованы; реальный OS/disk failure injection, disk-full и подтверждение поведения на физическом носителе остаются pending.
- Не проверены power-loss, файловая система/диск cache guarantees и field acceptance.
- DEV349C не публикует Point/Sequence state и не выдаёт Worker durable receipt/ACK. `VOLATILE_ACCEPTED` остаётся единственной действующей семантикой Worker Data Plane v1.0.

Эта реализация является начальной проверяемой основой, а не production-ready durable telemetry transaction.
