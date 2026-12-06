# ADR — Rust Engineering Core and Runtime Foundation AVIC

**Статус:** принято; обязательное архитектурное решение  
**Дата:** 2026-12-04  
**Область:** Engineering Model, FBD, Station Artifact, Rust Supervisor, Rust Station Runtime, Python Workbench, C Workers  
**Приоритет:** обязательный архитектурный постулат верхнего уровня. Применяется ко всем продуктам AVIC, PR, сервисам, сборкам Windows SCADA и будущим Linux Controllers. Изменить языковой стек можно только отдельным явно одобренным ADR; случайное появление Python-зависимости или второго исполнительного контура не считается допустимым отклонением.

## 1. Решение

**Неизменяемый целевой стек AVIC: Rust + C + HTML5/JavaScript.** Rust — инженерное ядро, API и единственная исполняемая платформа; C — изолированные протокольные Workers; HTML5/JavaScript — Workbench. **Python отсутствует в конечном продукте и не является целевой или обязательной runtime/build-зависимостью.** Существующий Python-код допускается исключительно как временный legacy/migration bridge и offline reference для проверки совместимости; его функции последовательно переносятся в Rust и HTML5/JavaScript, после чего Python-код удаляется. Нельзя создавать новые Python-сервисы, API, runtime, FBD-исполнители, протокольные драйверы или новые зависимости от Python.

Это означает:

1. Все новые функции, влияющие на семантику инженерной модели, компиляцию, исполнение, состояние станции, расписание, команды и runtime data, проектируются как Rust-owned contracts/services.
2. Rust владеет канонической типизированной моделью инженерных объектов и FBD, валидатором, компилятором и сборщиком Station Artifact. Реализация может вводиться поэтапно, но целевой контракт и семантика принадлежат Rust.
3. Rust Station Runtime — единственный владелец исполнения FBD, Point/Signal Runtime, instance state, runtime quality/freshness, Command Engine и runtime scheduling.
4. Rust Supervisor — единственный владелец жизненного цикла C Workers и системного runtime orchestration. Он не становится hot telemetry proxy.
5. HTML5/JavaScript предоставляет Workbench/UI, графические редакторы, формы настройки и визуализацию через версионированные Rust Engineering API. Rust предоставляет API, инженерные сервисы, авторизацию, аудит, диагностику, workflow orchestration и deployment contracts. Python в целевом продукте не требуется; до завершения миграции он может временно обслуживать существующие инженерные функции через Rust API, но не исполняет FBD, не владеет runtime point values и не является authoritative compiler/runtime.
6. C Workers выполняют только протокольный I/O и обмениваются данными/командами с Rust Station Runtime по утверждённым Data Plane и Command contracts.
7. Одна и та же Station Artifact и семантика FBD должны поддерживаться на Windows SCADA host и будущих Linux AVIC Controllers; различия платформ скрываются за Rust platform adapters.

## 2. Целевая архитектура

`HTML5/JavaScript Workbench/UI`
→ versioned authenticated Rust Engineering API
→ `Rust Engineering Core` (canonical model, type system, FBD compiler, validator, artifact builder, deployment planning)
→ signed/versioned `Station Artifact`
→ `Rust Supervisor + Rust Station Runtime`
→ `C Protocol Workers`.

Runtime data plane:
- C Worker → authenticated bounded Data Plane → Rust Station Runtime → Point/Signal Runtime → FBD and runtime consumers.
- FBD/authorized UI/API/Safety/Remote → Rust Command Gateway → ownership/lease/arbitration/validation → C Worker → protocol outcome; physical readback returns as telemetry.
- Supervisor owns process lifecycle/control plane only and does not proxy high-rate telemetry.

## 3. FBD normative contract

1. HTML5/JavaScript FBD editor is the presentation and editing surface. Legacy Python-authored pages/projects are migration inputs only. Pages, visual coordinates, symbols, wires and user-facing properties are engineering data, not executable Python programs.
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
| Workbench, UI, FBD visual editor | HTML5/JavaScript | Presentation/editing only; authenticated Rust APIs |
| Canonical engineering model and type system | Rust | Versioned authoritative contracts |
| FBD validation/compiler/IR/artifact builder | Rust | Deterministic, reproducible, fail-closed |
| Station Artifact signing/verification | Rust trust/deployment services | Artifact ID, schema/version, Generation and signature |
| FBD Scheduler and block execution | Rust Station Runtime | Sole execution authority |
| Point/Signal Runtime and instance state | Rust Station Runtime | Sole runtime value/state authority |
| Command/quality/alarm evaluation | Rust Station Runtime | Enforced policy and bounded execution |
| Worker lifecycle and fencing | Rust Supervisor | Sole OS process owner |
| Protocol I/O | C Workers | No independent durable store or Python runtime path |
| Workbench/UI | HTML5/JavaScript | Presentation only; authenticated Rust APIs
| Engineering APIs, security, audit, workflows, diagnostics | Rust | Authoritative services; no Python dependency |

## 5. Variant B: Workbench and Python retirement

The selected target is **Variant B: Rust Engineering Core + HTML5/JavaScript Workbench + Rust Runtime + C Workers**.

- The browser Workbench is a presentation/client layer. It communicates with Rust through versioned, authenticated APIs and does not own engineering semantics or runtime state.
- Rust owns project/station/device/point/FBD contracts, validation, compilation, artifact construction, security-sensitive workflows, deployment, diagnostics and runtime services.
- Python is a migration technology, not a required target dependency. Existing Python UI/backend modules may remain temporarily behind stable Rust-owned contracts while equivalent Rust services and browser UI are implemented.
- Migrate existing Workbench workflows incrementally; preserve project files, pages, connections, IDs, permissions and user settings. Do not perform a destructive rewrite.
- Python FBD definitions may be retained as compatibility metadata (names, icons, categories, ports, labels, parameter forms and page layout). Python calculations are legacy/reference behavior only and must not execute in production Runtime.
- Existing projects must pass versioned schema migration and golden compatibility tests. Incompatible conversions must be reported, never silently guessed.
- Python reference evaluators may be used only in offline differential tests, never as a parallel authority or production fallback.
- Remove all Python backend/runtime/build dependencies after the corresponding Rust APIs/services and HTML5 Workbench paths pass Windows/Linux regression and end-to-end acceptance. The final installer, controller image, service graph and supported deployment must not require Python to be installed.
- No new Python runtime blocks, protocol execution, point scheduler, process lifecycle or authoritative engineering services may be added.

## 5A. AI Assistant compatibility

AI Assistant is an optional, separately deployable capability and must not create a Python dependency.

- HTML5 Workbench communicates with a Rust AI Gateway/Assistant API.
- Rust owns identity, authorization, project context filtering, tool permissions, audit trail, rate limits, secrets/provider credentials, approval gates and all actions that mutate engineering artifacts.
- Model providers may be cloud-hosted or local/on-premises and are accessed through provider adapters. Provider SDKs or model runtimes must not be embedded in the deterministic Station Runtime control scan.
- AI may inspect, explain, draft and propose project/FBD/configuration changes. Changes are validated by the Rust Engineering Core and compiled through the normal artifact pipeline.
- AI must not directly write process outputs or bypass Command Gateway, leases, arbitration, interlocks, generation fencing or operator authorization. Any operational command remains subject to existing control policies and explicit approval where required.
- AI capability may be absent on embedded controllers; the Station Runtime must continue autonomously without AI, Python, cloud connectivity or Workbench.

## 5B. AI Network Engineering Assistant

AI-assisted network engineering is a first-class Workbench capability, especially for complex multi-subnet and multi-protocol installations. It is implemented without Python and remains separate from deterministic Station Runtime.

- The assistant may help design, inspect and troubleshoot network topology: interfaces, switches, VLANs, subnets, routes, gateways, DNS, NTP, firewalls/ACLs, certificates, addressing plans, BACnet/IP broadcast domains, BBMD/Foreign Device relationships, BACnet routing, Modbus TCP paths, serial gateways and controller/worker connectivity.
- It may correlate approved discovery results, device inventories, protocol diagnostics, packet/connection metadata, configuration exports and operator-provided network diagrams. Every finding must identify its evidence and confidence; unknown topology or device identity must remain explicitly unknown, never guessed.
- It may propose IP/subnet/VLAN plans, routing and firewall rules, BACnet BBMD/FD layouts, segmentation, port matrices, redundancy paths, commissioning sequences and troubleshooting steps. It should detect likely duplicate IPs, overlapping subnets, asymmetric routes, blocked ports, broadcast-domain mistakes, MTU/latency issues and conflicting network settings when evidence supports the finding.
- Rust Network Engineering Services own discovery orchestration, bounded diagnostics, topology/inventory models, credential handling, policy checks, change-plan validation, audit and execution adapters. AI is an advisory/planning client of these services, not a privileged network agent.
- Default operation is read-only and non-disruptive. Active scans, broadcast probes, load tests, controller reconfiguration, switch/firewall changes, route changes and network restarts require explicit scope, impact warning and authorized operator approval. Respect rate limits and device/site maintenance windows.
- All changes are represented as reviewable, versioned change plans with preconditions, affected assets, expected impact, validation checks and rollback/recovery steps. Where supported, stage changes and verify reachability/management access before committing; never apply a change that can strand the controller or remove its recovery path without an approved recovery plan.
- Credentials, private keys, community strings and other secrets must never be sent to model providers as raw context. Use Rust-managed secret references and narrowly scoped tool execution.
- Network configuration changes affecting live control communications must preserve worker leases, runtime generation fencing, command safety and local autonomous operation. AI must never bypass the Rust Supervisor, security policy or device-native authorization.
- The assistant can generate topology diagrams, port matrices, addressing plans, commissioning reports and evidence-linked troubleshooting records. These artifacts are proposals until reviewed and accepted by an authorized engineer.

## 6. Required implementation sequence and gates

**Gate A — Canonical model and contracts**
- Define stable IDs, typed values, ports, quality, timestamps, source identity, Generation, page/group references, block/library versions and state schemas.
- Define versioned Rust Engineering API and error/diagnostic contract for the HTML5/JavaScript Workbench; temporary Python migration adapters are non-authoritative.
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
- Expose the authenticated Rust Engineering API used by the HTML5/JavaScript Workbench; no Python service may be required for a headless controller.
- Define Rust-owned network inventory/topology and safe diagnostics APIs before enabling AI network tools.
- Add AI Gateway tool scopes for network read/diagnose/plan separately from privileged network change execution.
- No test-only authority, fixed production secret, bypass endpoint or fail-open stub.
- Preserve Control Plane / Data Plane separation and bounded IPC.

**Gate E — compatibility and acceptance**
- Differential tests against legacy Python reference behavior for defined semantics.
- Unit, property, fuzz, fault-injection, deterministic replay, load/soak and cross-platform tests.
- End-to-end: project edit → compile → signed artifact → stage/activate → Runtime execute → point tree/alarms/history/graphics → protocol binding and command/readback.
- Only after positive Windows and Linux E2E acceptance may corresponding Python execution paths be removed and the capability marked ACCEPTED.

## 7. Non-goals and prohibitions

- Do not rewrite the entire AVIC repository destructively or discard existing projects/Workbench workflows; migrate them incrementally to the HTML5/JavaScript Workbench.
- Do not make Python a fallback executor when Rust is unavailable.
- Do not create separate Python and Rust Point Registries or competing runtime values.
- Do not execute arbitrary Python code inside FBD blocks.
- Do not let FBD or protocol bindings bypass Command Gateway, leases, arbitration, fencing, generation, quality or interlocks.
- Do not claim Rust engineering core, FBD runtime, compiler or controller deployment production-ready merely because contracts or partial code exist.
- Do not weaken existing security, IPC, worker lifecycle, artifact trust, Data Plane, Windows/Linux or acceptance gates to accelerate migration.

## 8. Required architecture review

Every change touching FBD, points, Station Artifact, compiler, runtime, commands, protocol bindings or deployment must answer:
1. Is Rust the authoritative owner of semantics/state/execution?
2. Is every remaining Python use explicitly temporary migration/offline-test code, with an owner and removal gate? Is the target runtime, installer and controller independent of Python?
3. Is there exactly one Point/Signal Runtime and one command authority?
4. Are Artifact ID, schema version, Generation and state migration explicit?
5. Are Windows and Linux behavior/contracts equivalent?
6. Are bounded execution, fault isolation, security and deterministic behavior preserved?
7. Are SPECIFIED / IMPLEMENTED / TESTED / ACCEPTED statuses reported separately?
8. For AI network assistance, are findings evidence-backed, actions scoped and approved, secrets protected, and rollback/recovery paths defined?

**Итоговый постулат (Variant B):** HTML5/JavaScript — Workbench; Rust — каноническое инженерное ядро, API, компилятор и единственный Runtime; C — протокольные Workers. Python — только временный миграционный слой, не обязательная зависимость целевого продукта. AI Assistant подключается через Rust AI Gateway и не требует Python. Одна инженерная модель, один Station Artifact, один исполнитель и единое пространство точек AVIC.
