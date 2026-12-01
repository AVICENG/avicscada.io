# DEV349B — Durable Ingress WAL Record Codec

Дата: 01.12.2026  
Статус: Draft implementation foundation  
База: DEV349A / PR #96

## 1. Назначение

DEV349B реализует deterministic binary codec одной telemetry commit record и bounded scanner concatenated record bytes. Код не открывает файлы, не пишет на диск, не выполняет fsync, не блокирует journal, не восстанавливает Station state и не выдаёт ACK.

## 2. Format v1.0

Все целочисленные поля — unsigned big-endian. Fixed header — 100 bytes. Trailer — 32-byte SHA-256 digest. Total record length включает header, variable fields, payload и trailer.

| Offset | Size | Field |
|---:|---:|---|
| 0 | 8 | Magic ASCII AVICWAL1 |
| 8 | 2 | Format major = 1 |
| 10 | 2 | Format minor = 0 |
| 12 | 2 | Header size = 100 |
| 14 | 2 | Record kind = 1 (TelemetryBatchCommit) |
| 16 | 4 | Total record length |
| 20 | 8 | Journal commit index |
| 28 | 8 | Station Generation |
| 36 | 8 | Worker frame sequence |
| 44 | 8 | Correlation ID (diagnostic only; not idempotency key) |
| 52 | 2 | Station ID byte length |
| 54 | 2 | Artifact ID byte length |
| 56 | 2 | Worker ID byte length |
| 58 | 2 | Worker session ID byte length |
| 60 | 4 | Payload byte length |
| 64 | 4 | Flags; v1.0 requires zero |
| 68 | 32 | SHA-256 of exact payload bytes |
| 100 | variable | Station ID, Artifact ID, Worker ID, Session ID, payload in that order |
| final 32 | 32 | SHA-256 of all preceding record bytes |

Bounds:
- payload: 1 byte … 1 MiB;
- station ID: 1…128 ASCII bytes;
- artifact ID: 1…128 ASCII bytes;
- worker ID: 1…64 bytes using Data Plane Worker ID alphabet;
- session ID: 1…64 ASCII bytes;
- total record: at most 2 MiB;
- scan result: at most 65,536 record index entries per invocation.

The format is a storage envelope, not a C Worker wire frame. It stores the exact validated Worker telemetry payload and trusted Host metadata.

## 3. Integrity and fail-closed validation

Encoder/decoder validate:
- magic, major/minor, header size, record kind, flags;
- total length and exact variable-length arithmetic;
- all identity fields and sequence/index nonzero requirements;
- payload and record size ceilings before variable data processing;
- payload SHA-256 and full record SHA-256.

Unknown version/kind/flags, invalid identity, invalid lengths or digest mismatch are errors. No best-effort decoding or default values.

Payload digest supports idempotency binding to a batch key. Record digest detects accidental corruption of the complete serialized record. SHA-256 is integrity evidence, not authentication/signature and not proof that storage hardware honored flush.

## 4. Bounded scanner

scan_ingress_journal(bytes, first_commit_index, max_records):
- parses concatenated records without modifying the input;
- checks fixed header before trusting record length;
- validates bounded metadata/payload lengths and computed total length;
- fully decodes/digest-checks each complete record;
- requires exact contiguous commit indexes from first_commit_index;
- returns record offsets/index metadata, valid byte prefix and next commit index;
- reports a partial final header/body as incomplete_tail so a later filesystem owner can truncate only that tail;
- fails closed on any complete malformed record, digest mismatch, commit-index gap/regression or record limit overflow.

The scanner does not skip a corrupt complete record and does not itself truncate files. A caller must distinguish incomplete final append from full-record corruption.

## 5. Golden vector and tests

A fixed golden vector pins:
- header offsets/endian;
- stable field order;
- payload digest;
- full-record digest;
- exact encoded bytes across toolchains/platforms.

Unit tests cover encode/decode golden vector, payload/header tampering, truncation, length mismatch, unknown version/kind/flags, invalid identities, zero generation/commit index, payload ceiling, multiple records, commit index continuity, partial tail and complete corruption.

## 6. Ownership and next stage

- Rust Station Runtime owns codec and later WAL.
- Rust Supervisor does not own journal or telemetry.
- Python Core authors Manifest/config only.
- C Worker does not write journal or choose commit index.
- Worker Data Plane v1.0 ACK remains volatile acceptance; this codec does not change it.
- DEV349C adds cross-platform single-writer file append/flush/lock and file recovery tests.
- DEV349D adds atomic batch commit, durable receipt/idempotency and cursor recovery.
- DEV349E adds checkpoint, compaction and retention.
- DEV349F adds the versioned transport receipt extension and C Worker retry behavior.

## 7. Non-claims

No filesystem persistence, durable ACK, WAL append, fsync, replay, checkpoint, compaction, crash recovery, idempotency table, command journal or production durability is implemented by DEV349B.
