# DEV348C — PointValue v2: Source Quality / Effective Quality Contract

Дата: 01.12.2026  
Статус: Draft architecture contract; обязательное review до schema implementation  
База: DEV348B / PR #88  
Область: Canonical Point/Signal Runtime value и граница Worker sample → Station Runtime

## 1. Почему требуется v2

Текущий Rust PointValue v1 содержит одно поле `quality` с вариантами Good, Uncertain, Bad, CommLost. Одно поле смешивает два разных источника истины:

1. состояние качества измерения, сообщённое источником/протокольным адаптером;
2. оценку AVIC о пригодности значения сейчас с учётом свежести, связи, конфигурации и Runtime состояния.

Эти причины могут сосуществовать. Например, источник последним сообщил Bad, затем связь пропала. Если одно поле заменить на CommLost, теряется последняя source quality; если оставить Bad, скрывается текущая потеря связи. v2 разделяет домены и сохраняет оба факта.

Этот документ задаёт schema contract, а не утверждает, что v2 уже реализована.

## 2. Два разных объекта — WorkerSample и Canonical PointValue

Нельзя принимать Effective Quality из C Worker: Worker не владеет Point Class, Manifest policy или Runtime freshness deadlines.

### 2.1 WorkerSampleV2 — входной sample

Источник: аутентифицированный Worker Data Plane session. Worker передаёт только наблюдаемые данные:

- `value` — typed value;
- `source_quality` — качество, декодированное из протокольного статуса по версионированной mapping table;
- `source_status` — optional bounded protocol status (namespace + code), только если драйвер имеет документированный native status;
- `source_timestamp_ns` — optional normalized UTC Unix-epoch nanoseconds;
- `source_timestamp_basis` — `UTC_UNIX_EPOCH_NANOSECONDS`, `UNKNOWN` или `NOT_PROVIDED`;
- `source_timestamp_precision_ns` — optional declared source precision; for a trusted valid timestamp it is required and greater than zero;
- `native_source_sequence` — optional protocol sequence/event counter, independent of both Worker frame and Point sequence;
- `point_sequence` — per-point monotonic sequence;
- `generation` — active fencing generation;
- `source_id` — registered source identity;
- `schema_version` — WorkerSample schema version.

WorkerSample **не содержит**:
- effective_quality;
- quality_reason, назначенный Runtime;
- Point Class ID/version или delivery policy;
- Runtime freshness deadline / monotonic timestamps;
- command result, ACK physical actuation или readback claim.

Point Class назначается Workbench/Manifest и разрешается Rust Runtime по trusted registry binding (Station + point ID + registered source + Generation). Worker не может переопределить binding в payload.

### 2.2 Canonical PointValueV2 — Runtime-owned state

Rust Station Runtime создаёт canonical envelope после валидации WorkerSample и применения manifest-bound policy:

- typed `value`;
- `source_quality`;
- `effective_quality`;
- optional `source_status`;
- optional `source_timestamp`;
- `receive_timestamp` (AVIC wall-clock receive time);
- `server_timestamp` (AVIC wall-clock commit time);
- `freshness_basis` и freshness diagnostics;
- `quality_reason` (Runtime reason);
- `generation`, `point_sequence`, `source_id`;
- `point_class_id` / `point_class_version` (resolved from signed Manifest, not Worker payload);
- `schema_version = 2`.

Canonical PointValueV2 is the only Point/Signal state consumed by FBD, Workbench views, history/trend and Command Engine validation. All consumers must see effective quality, not a silently inferred Good.

## 3. Quality domains and values

### 3.1 SourceQuality

Closed enum:
- `GOOD`
- `UNCERTAIN`
- `BAD`
- `UNKNOWN`

`UNKNOWN` means the driver cannot map the source's status with sufficient evidence. It is not equivalent to GOOD or UNCERTAIN. Unknown native status remains diagnosable through optional source_status. A driver mapping table must be versioned and tested for each protocol/device family.

SourceQuality has no `COMM_LOST`: source measurement quality and communication state are separate domains. If a protocol explicitly reports communication loss, it is represented as source communication state/status evidence, not as a fabricated measurement quality.

### 3.2 EffectiveQuality

Closed enum:
- `GOOD`
- `UNCERTAIN`
- `BAD`
- `COMM_LOST`

EffectiveQuality is computed only by Rust Station Runtime from source quality plus trusted Point Class policy, source/channel state and freshness evidence.

Initial target precedence:
1. Configuration/binding/generation invalid or source unknown → not GOOD; explicit runtime reason.
2. Confirmed communication loss or applicable freshness/lease deadline expiry → COMM_LOST.
3. Otherwise preserve source BAD.
4. Otherwise preserve source UNCERTAIN / UNKNOWN as UNCERTAIN (UNKNOWN reason remains explicit; policy may choose BAD for safety-critical class, never GOOD).
5. GOOD only when source_quality GOOD and all applicable binding, source-state and freshness checks pass.

Precedence determines only the effective summary. It never erases source_quality or source_status. A safety-critical Point Class may select a stricter fail-closed mapping, but cannot weaken the global rule that unknown evidence is never GOOD.

### 3.3 Quality reason

Use a stable namespaced reason code, not free-form text as machine contract. Minimum reason set:
- `NONE`
- `SOURCE_UNCERTAIN`
- `SOURCE_BAD`
- `SOURCE_STATUS_UNKNOWN`
- `SOURCE_MAPPING_UNAVAILABLE`
- `SOURCE_COMMUNICATION_LOST`
- `FRESHNESS_EXPIRED`
- `SUBSCRIPTION_LEASE_EXPIRED`
- `SOURCE_TIMESTAMP_INVALID`
- `SOURCE_TIMESTAMP_TOO_OLD`
- `SOURCE_TIMESTAMP_IN_FUTURE`
- `POINT_BINDING_INVALID`
- `GENERATION_FENCED`
- `SAMPLE_SEQUENCE_INVALID`
- `RUNTIME_RECOVERING`

The effective reason identifies the dominant effective state. Additional simultaneous conditions are exposed as a bounded set of diagnostic flags/reason events, not by overwriting source quality. Stable codes are versioned; UI-localized text is separate.

## 4. Freshness fields and clocks

Canonical PointValue v2 may expose:
- `last_valid_receive_timestamp_ns` — wall-clock audit timestamp of last accepted valid sample;
- `source_timestamp_ns` — source wall-clock timestamp, optional;
- `source_timestamp_quality` — `VALID`, `MISSING`, `INVALID`, `UNTRUSTED`; an unparseable/invalid source timestamp may have no normalized numeric value while retaining `INVALID` plus `UNKNOWN` basis;
- `freshness_state` — `NOT_APPLICABLE`, `FRESH`, `AT_RISK`, `EXPIRED`;
- `freshness_basis` — `SOURCE_TIMESTAMP`, `RECEIVE_TIME`, `SUBSCRIPTION_LEASE`, `NONE`;
- `age_at_snapshot_ns` — derived age for this snapshot, not an absolute clock value.

The actual deadline and last monotonic tick are internal Station Runtime state, not portable wire fields. Use monotonic clock for expiry calculations. Never serialize monotonic tick as cross-process or cross-host absolute time.

Wall-clock timestamps are for audit/display/correlation. NTP/manual clock correction must not alter monotonic deadline behavior. If source timestamp is absent or untrusted, retain that fact; never fill it from receive time. Point Class decides whether receive-time freshness is valid evidence for the given delivery mode.

## 5. Sample acceptance and state transition

1. Authenticate Worker session and bind Worker ID to registered source.
2. Validate protocol/schema major, point ID, source binding, Generation, point sequence and payload limits.
3. Resolve Point Class exclusively from active signed Station Manifest.
4. Decode source quality using the driver's versioned mapping; unmapped status becomes UNKNOWN.
5. Validate source timestamp and timestamp policy.
6. Admit sample through bounded per-Worker ingress; ACK means admitted/committed according to the Data Plane contract, not physical actuation.
7. Rust Station Runtime updates source value/quality and receive metadata atomically.
8. Freshness evaluator recomputes effective quality using monotonic deadline and delivery mode.
9. Publish one coherent PointValue snapshot to FBD/UI/history/Command validation.

Rejected sample must not mutate last-known value, source quality, effective quality or accepted sequence. Rejection reason is separately observable. Exact duplicate retry remains idempotent under the Worker frame contract.

Reconnect, Worker READY or transport ACK alone does not restore effective GOOD. Recovery requires a new valid sample, or a protocol/class-defined reaffirmation that is explicitly allowed to refresh communication evidence without pretending the measurement value/source timestamp changed.

## 6. Sequence and Generation

Keep three independent domains:
- Worker frame sequence: one per TELEMETRY_BATCH per Worker session Generation.
- Point sequence: one per point publication; semantics from Point Class.
- Native source sequence: protocol-specific sequence/event counter, optional.

Point sequence is stored as `point_sequence` in v2 (legacy v1 field `sequence` maps to it during compatibility). Sequence gaps create point-level loss only when the class declares `contiguous_expected`. A frame gap alone never identifies affected points.

Generation fences all samples. On Generation advance, previous session samples cannot overwrite new state. Generation migration/checkpoint rules are separate; no old-generation sample is accepted after activation.

## 7. v1 compatibility and migration

- v1 remains readable for legacy snapshots and migration tools.
- v1 `quality` cannot be losslessly split into source/effective domains in all cases. Migration must mark provenance as `LEGACY_V1_AMBIGUOUS`; do not infer source_quality=GOOD from effective COMM_LOST or vice versa.
- New v2 writers must emit both quality domains and reason metadata.
- No silent downgrade from v2 to v1 when source/effective differ or freshness metadata is present.
- During mixed-version rollout, Runtime/Manifest declares minimum supported PointValue schema. Unknown major version is rejected fail-closed.
- V1 compatibility adapter is a bounded, explicit ingress/egress adapter; it is not a second Point Runtime owner and does not compute production freshness.
- Persisted history retains original schema version and migration provenance; migration must not rewrite historical facts as if they were originally v2.

## 8. Persistence, snapshots and HA

PointValueV2 is the canonical state model, but this document does not choose WAL storage or HA replication protocol.

- Durable journal must record accepted sample/state transitions with schema version, Generation, point sequence and deterministic commit ordering.
- Recovery must reconstruct source/effective domains without synthesizing freshness or source timestamps.
- Monotonic deadlines are re-based after restart from persisted policy and wall-clock/receive evidence; uncertainty during recovery must fail closed, never assume fresh.
- HA replication must preserve one logical writer/Generation/epoch and deterministic ordering; standby cannot publish effective GOOD merely because it has a recent replicated snapshot.
- Exact WAL, checkpoint, replay, retention and crash consistency are specified separately in DEV349.

## 9. Acceptance matrix

| Scenario | Source Quality | Effective Quality | Required behavior |
|---|---|---|---|
| Good source, valid fresh sample | GOOD | GOOD | accept |
| Source reports Uncertain | UNCERTAIN | UNCERTAIN | preserve source reason |
| Source reports Bad | BAD | BAD | preserve source reason |
| Unknown native source status | UNKNOWN | UNCERTAIN or stricter class policy | never GOOD |
| Source Good, periodic deadline expires | GOOD | COMM_LOST | source domain remains GOOD; freshness reason explicit |
| Source Bad, then communication lost | BAD | COMM_LOST | preserve BAD source quality |
| Reconnect/READY without new sample | prior value | prior effective state / recovering | no automatic GOOD |
| New valid Good sample after recovery | GOOD | GOOD only after all checks | restore |
| ON_CHANGE with no reaffirmation and unchanged value | prior | unchanged per class; no false expiry | no fabricated CommLost |
| EVENT_DRIVEN subscription healthy, no events | prior | unchanged | no event-silence timeout |
| Frame gap with unknown point membership | unchanged | unchanged; Worker gap diagnostic | no mass quality mutation |
| stale Generation sample | — | unchanged | reject and audit |
| invalid/untrusted source timestamp | source quality preserved | class-specific non-GOOD reason | do not fabricate timestamp |
| v1 CommLost migrated to v2 | LEGACY_V1_AMBIGUOUS | COMM_LOST (if preserved as effective) | source quality remains unknown/ambiguous |

## 10. Versioning and security constraints

The additive DEV348D Rust type foundation currently models these fields with closed enums and bounded identity/status validation. Native source sequence remains protocol-opaque (including zero-based values); invalid/untrusted timestamp provenance can be retained without fabricating a normalized timestamp. It deliberately does not yet provide serde serialization, wire codec, IPC integration or runtime transitions. The Rust types are not a production schema acceptance by themselves.

- v2 schema has a new major version; field additions that alter semantics require explicit versioning.
- Closed enums reject unknown critical values; optional diagnostic extensions are namespaced and bounded.
- Point IDs and source IDs are resolved against trusted Station Manifest/Worker Registry, not accepted as arbitrary routing authority.
- Worker cannot set EffectiveQuality, Point Class, freshness deadline or command ownership.
- Payload and diagnostic collection sizes are bounded; no unbounded per-point event arrays.
- Quality mapping tables are versioned per driver/protocol/device family and tested with known status vectors.
- No direct Python mutation path into production Point Runtime.

## 11. Implementation sequence (not part of this design PR)

1. Review/approve DEV348B Point Class contract and this v2 contract together.
2. Add Rust schema types and strict v1/v2 codec/compatibility tests.
3. Add Manifest Point Class registry and loader validation.
4. Implement deterministic monotonic Freshness Evaluator in Rust Station Runtime.
5. Add bounded diagnostics and quality transition event stream.
6. Add driver mapping vectors and test all C Workers one by one.
7. Add persistence/replay under DEV349, then HA replication/fencing.
8. Only after hardware acceptance, enable effective CommLost and quality-based command interlocks in production.

## 12. Explicit non-claims

Not implemented by this document:
- Rust PointValueV2 structs/codecs;
- schema migration executable;
- Point Class registry/compiler;
- freshness scheduler/evaluator;
- protocol-specific source quality maps;
- durable journal/WAL/checkpoint/replay;
- history migration;
- Command Engine integration;
- operator UI/alarms;
- production driver admission or hardware acceptance.

**Status:** Draft. No production code may claim PointValue v2 or effective freshness quality until implementation and acceptance tests are merged.
