# ADR — Rust Engineering Core and Runtime Foundation AVIC

**Статус:** принято; обязательное архитектурное решение  
**Дата:** 2026-12-04  
**Область:** Engineering Model, FBD, Station Artifact, Rust Supervisor, Rust Station Runtime, Python Workbench, C Workers  
**Приоритет:** дополняет ADR C Workers only и нормативные Runtime/Data Plane contracts. При конфликте языковой политики этот ADR задаёт границы инженерного ядра; он не отменяет уже утверждённые протоколы IPC, безопасности и deployment.

## 1. Решение

Rust является фундаментом инженерного ядра и всей исполняемой платформы AVIC. Python остаётся инженерной оболочкой/Workbench и интерфейсным слоем. C остаётся уровнем изолированных протокольных Workers.

Это означает:

1. Все новые функции, влияющие на семантику инженерной модели, компиляцию, исполнение, состояние станции, расписание, команды и runtime data, проектируются как Rust-owned contracts/services.
2. Rust владеет канонической типизированной моделью инженерных объектов и FBD, валидатором, компилятором и сборщиком Station Artifact. Реализация может вводиться поэтапно, но целевой контракт и семантика принадлежат Rust.
3. Rust Station Runtime — единственный владелец исполнения FBD, Point/Signal Runtime, instance state, runtime quality/freshness, Command Engine и runtime scheduling.
4. Rust Supervisor — единственный владелец жизненного цикла C Workers и системного runtime orchestration. Он не становится hot telemetry proxy.
5. Python предоставляет Workbench/UI, графические редакторы, формы настройки, инженерные workflow, визуализацию, диагностику и orchestration через версионированные Rust API/IPC. Python не исполняет FBD, не владеет runtime point values и не является вторым runtime/compiler authority.
6. C Workers выполняют только протокольный I/O и обмениваются данными/командами с Rust Station Runtime по утверждённым Data Plane и Command contracts.
7. Одна и та же Station Artifact и семантика FBD должны поддерживаться на Windows SCADA host и будущих Linux AVIC Controllers; различия платформ скрываются за Rust platform adapters.

## 2. Целевая архитектура

`Python Workbench/UI`
→ versioned authenticated Engineering API
→ `Rust Engineering Core` (canonical model, type system, FBD compiler, validator, artifact builder, deployment planning)
→ signed/versioned `Station Artifact`
→ `Rust Supervisor + Rust Station Runtime`
→ `C Protocol Workers`.

Runtime data plane:
- C Worker → authenticated bounded Data Plane → Rust Station Runtime → Point/Signal Runtime → FBD and runtime consumers.
- FBD/authorized UI/API/Safety/Remote → Rust Command Gateway → ownership/lease/arbitration/validation → C Worker → protocol outcome; physical readback returns as telemetry.
- Supervisor owns process lifecycle/control plane only and does not proxy high-rate telemetry.

## 3. FBD normative contract

1. Python FBD editor is a presentation and editing surface. Pages, visual coordinates, symbols, wires and user-facing properties are engineering data, not executable Python programs.
2. FBD project model is canonical, typed, versioned and platform-neutral. Pages are views/organizational units over a station-wide graph; page boundaries do not create independent execution domains.
3. Cross-page links resolve to stable signal/point identities. Moving or copying a page/group must preserve identity rules and explicitly remap cloned identities; it must never silently duplicate a live Point ID.
4. Rust compiler validates types, ports, parameter ranges, graph connectivity, cycles, execution domains, task periods, resource budgets and block/library versions before producing an executable artifact.
5. Rust Runtime executes all standard block semantics (Boolean, arithmetic, compare, selection, edge/trigger, timers, counters, PID, latch, interlock and future approved blocks). No Python callback/eval/plugin is permitted in the real-time execution path.
6. Stateful block instances have explicit instance identity, typed state schema, initialization/reset behavior, retention policy and migration policy across Artifact Generation changes. State migration must be deterministic and fail closed on incompatible schemas.
7. Scheduler defines deterministic task periods, ordering, dependency handling, overrun behavior, bounded execution budgets and fault isolation. No unbounded queues or blocking I/O/fsync/network operations in the control scan.
8. User-defined reusable FBD blocks are compiled into the same Rust-compatible graph/IR and execute under the same runtime rules. Arbitrary Python code is not an executable block format.
9. FBD outputs are canonical station signals/points and can be consumed by alarms, trends/history, graphics, schedules, API and protocol bindings without duplicate point stores.
10. Protocol exposure of an FBD point is a typed protocol binding/projection, not a second point identity or a bypass around Rust Command Engine. Commands and readback remain distinct.

## 4. Responsibility matrix

| Area | Owner | Boundary |
|---|---|---|
| Workbench, UI, FBD visual editor | Python | Presentation/editing only; no runtime execution |
| Canonical engineering model and type system | Rust | Versioned authoritative contracts |
| FBD validation/compiler/IR/artifact builder | Rust | Deterministic, reproducible, fail-closed |
| Station Artifact signing/verification | Rust trust/deployment services | Artifact ID, schema/version, Generation and signature |
| FBD Scheduler and block execution | Rust Station Runtime | Sole execution authority |
| Point/Signal Runtime and instance state | Rust Station Runtime | Sole runtime value/state authority |
| Command/quality/alarm evaluation | Rust Station Runtime | Enforced policy and bounded execution |
| Worker lifecycle and fencing | Rust Supervisor | Sole OS process owner |
| Protocol I/O | C Workers | No independent durable store or Python runtime path |
| Visualization, engineering reports, workflows | Python | Read/diagnose through authenticated APIs |

## 5. Python compatibility and migration

This ADR does not require a destructive rewrite or immediate removal of existing Python editor code.

- Existing Python FBD block definitions may be retained as UI metadata/compatibility descriptors: names, icons, categories, ports, labels, parameter forms and page rendering.
- Any Python implementation currently calculating block outputs is legacy/reference behavior only. It must not be used by production Station Runtime after the corresponding Rust implementation is accepted.
- Existing projects/pages/connections/parameters must be migrated through versioned schema migrations. Stable IDs and user data must be preserved; incompatible conversions must be reported, not silently guessed.
- During migration, Python reference evaluators may be used only in offline tests/differential validation and must be clearly marked non-production. They must not run in parallel with Rust in a way that creates two authoritative values or side effects.
- Remove/disable Python execution paths only after Rust production composition, artifact compatibility, state migration, and positive E2E tests pass on Windows and Linux.
- No new Python runtime blocks, Python protocol execution, Python point scheduler or Python process lifecycle path may be added.

## 6. Required implementation sequence and gates

**Gate A — Canonical model and contracts**
- Define stable IDs, typed values, ports, quality, timestamps, source identity, Generation, page/group references, block/library versions and state schemas.
- Define versioned Python↔Rust Engineering API and error/diagnostic contract.
- Define schema compatibility and migration rules.

**Gate B — Rust compiler and artifact**
- Parse/validate canonical FBD graph.
- Produce deterministic IR and signed/versioned Station Artifact.
- Validate cycles, types, resource budgets, task periods and unsupported blocks.
- Add golden fixtures for existing Python-authored projects.

**Gate C — Rust execution**
- Implement bounded deterministic scheduler and standard block runtime.
- Implement per-instance state and controlled state migration.
- Integrate FBD signals with the same Point/Signal Runtime and quality/freshness model used by protocol points.
- Implement safe command path through LEASE → ARB → VALID and readback separation.

**Gate D — production composition**
- Wire the real Rust Engineering Core, Artifact verifier, Supervisor and Station Runtime into production composition roots on Windows and Linux.
- No test-only authority, fixed production secret, bypass endpoint or fail-open stub.
- Preserve Control Plane / Data Plane separation and bounded IPC.

**Gate E — compatibility and acceptance**
- Differential tests against legacy Python reference behavior for defined semantics.
- Unit, property, fuzz, fault-injection, deterministic replay, load/soak and cross-platform tests.
- End-to-end: project edit → compile → signed artifact → stage/activate → Runtime execute → point tree/alarms/history/graphics → protocol binding and command/readback.
- Only after positive Windows and Linux E2E acceptance may corresponding Python execution paths be removed and the capability marked ACCEPTED.

## 7. Non-goals and prohibitions

- Do not rewrite the entire AVIC repository or discard the current Workbench.
- Do not make Python a fallback executor when Rust is unavailable.
- Do not create separate Python and Rust Point Registries or competing runtime values.
- Do not execute arbitrary Python code inside FBD blocks.
- Do not let FBD or protocol bindings bypass Command Gateway, leases, arbitration, fencing, generation, quality or interlocks.
- Do not claim Rust engineering core, FBD runtime, compiler or controller deployment production-ready merely because contracts or partial code exist.
- Do not weaken existing security, IPC, worker lifecycle, artifact trust, Data Plane, Windows/Linux or acceptance gates to accelerate migration.

## 8. Required architecture review

Every change touching FBD, points, Station Artifact, compiler, runtime, commands, protocol bindings or deployment must answer:
1. Is Rust the authoritative owner of semantics/state/execution?
2. Does Python remain presentation/orchestration only?
3. Is there exactly one Point/Signal Runtime and one command authority?
4. Are Artifact ID, schema version, Generation and state migration explicit?
5. Are Windows and Linux behavior/contracts equivalent?
6. Are bounded execution, fault isolation, security and deterministic behavior preserved?
7. Are SPECIFIED / IMPLEMENTED / TESTED / ACCEPTED statuses reported separately?

**Итоговый постулат:** Python — инженерный Workbench; Rust — каноническое инженерное ядро, компилятор и единственный runtime; C — протокольные Workers. Одна инженерная модель, один Station Artifact, один исполнитель и единое пространство точек AVIC.
