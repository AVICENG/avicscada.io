# AVIC — новая архитектура на основе материалов Niagara 4.7 / функционального ориентира Niagara 5

**Статус:** проектная архитектура v1.0; не является заявлением о реализации.  
**Базовый кодовый срез:** `2dad224c09dfba1977bcef1191ebb96c1ee0504f` (Rust-only integration anchor, 6 Cargo manifests, 0 Python artifacts по recursive tree).  
**Целевая линия:** C Protocol Workers → Rust Core / Station Runtime → HTML5 / JavaScript Workbench.  
**Эталон функций:** Niagara 5; изученные XML-манифесты Niagara 4.7.110.32 используются как доказательные сведения о типах, профилях, зависимостях и интеграционных точках.

---

## Источники и сохранность материалов

Полный перечень разобранных Niagara-модулей, повторы, отсутствующие модули и границы сохранности исходных XML ведутся в отдельном [реестре материалов Niagara](./NIAGARA_MODULE_EVIDENCE_REGISTER_RU.md). Перед запросом любого следующего модуля сверяться с этим реестром, чтобы не просить уже присланное повторно.

Реестр сохраняет инвентаризацию и архитектурные выводы. Побайтный архив всех XML, присланных текстом в чате, не заявляется: оригиналы должны сохраняться отдельными XML-файлами с SHA-256, без реконструкции по памяти.

## 1. Цель и правила

AVIC строится как самостоятельная промышленная SCADA/engineering platform. Из Niagara заимствуются проверяемые функциональные модели и UX-паттерны, но не Java/Baja runtime и не реализация Tridium.

Обязательные правила:

1. Rust владеет канонической инженерной моделью, типами, командами, валидацией, компиляцией FBD, Station Runtime, Scheduler, Point/Signal Runtime, Historian, Alarm/Event services, deployment и security.
2. C Workers выполняют только протокольный I/O и ограниченное discovery. Worker lifecycle, process identity, serial/network resource leases, generation fencing и recovery принадлежат Rust Supervisor.
3. HTML/CSS/JavaScript — только клиент и presentation/editor layer. Никакая инженерная бизнес-логика, FBD execution или физическая команда не должна жить только в браузере.
4. Python исключён из продукта, исходников, тестов, build tooling, packaging и CI. Старую Python UI/runtime ветку не переносить.
5. Одна каноническая модель используется Engineering Workbench, Station Runtime, published operator pages и контроллером.
6. Все команды проходят через Rust Command Ownership, server-side authorization, lease/authority, priority arbitration, generation, quality, interlock, bounded queue и audit.
7. Ни одна функция не считается готовой по одному XML, экрану, имени типа, API DTO или тестовому файлу. Готовность подтверждается exact commit, сборкой, тестами и end-to-end acceptance.

## 2. Слои платформы

| Слой | Владение | Основные модули AVIC |
|---|---|---|
| Engineering Workbench | Навигация, редакторы, инспектор, вкладки, локализация, действия | `avic-workbench-web` (HTML/CSS/JS), Rust Engineering API |
| Engineering Core | Project/Station model, Type Registry, repository, validation, commands, FBD compiler, artifact builder | `avic-engineering-core` |
| Runtime Host / Supervisor | Worker lifecycle, watchdog, fencing, process identity, host resources, serial lease | `avic-system-runtime` |
| Station Runtime | FBD IR execution, scan scheduler, Point/Signal Runtime, state, Command Ownership | `avic-system-runtime` |
| C Protocol Workers | BACnet/IP, BACnet MS/TP, Modbus TCP, Modbus RTU, future protocols | `native-workers/*` |
| Web/API | Authenticated same-origin APIs, session/CSRF, published pages | Rust Engineering Host/API |
| Operational services | History, alarms/events, schedules, notifications, reports | Rust services; isolated from critical scan |
| Controller target | Same Station Artifact and Runtime profile without Workbench | Rust Station Runtime + required C Workers |

Supervisor is the process control plane, not the hot telemetry router. Worker Data/Control IPC connects C Worker directly to Station Runtime. Host Control IPC and Station Protocol remain separate versioned contracts.

## 3. Каноническая модель объектов

Один canonical object ID на объект во всех представлениях. Минимальная иерархия:

`Installation → Project → Application → Station → Network → DriverInstance → Device → Point`

Связанные инженерные объекты:

- `FbdGraph → FbdPage → Block → Port → Connection`
- `GraphicsDocument → Page → Layer → Widget → Binding`
- `Schedule → WeeklyEvent / SpecialEvent / Trigger`
- `AlarmClass → AlarmSource → AlarmRecord → Acknowledge / Recipient`
- `HistoryExtension → HistoryRecord / Group / Rollup`
- `Dashboard → Widget / ChartBinding`
- `User → RoleAssignment → Scope / Permission`
- `StationArtifact → Manifest / Generation / Dependency`

Каждый объект имеет тип, ID, revision, schema version, parent/scope, typed properties, dependency edges, permissions и audit metadata where applicable. UI не создаёт параллельную локальную модель; browser state ограничивается selection, view state и unsaved editor buffer.

## 4. Типовая система и property editors

Основание Niagara: `bajaui-wb`, `webEditors-ux`, `control-rt`, `driver-rt`, `gx-rt`, `schedule-rt`, `alarm-rt`.

AVIC implementation:

- Rust Type Registry: stable `type_id`, schema version, property schema, default policy, validation, migration and capability flags.
- Rust Slot/Property Registry: typed values, read/write/invoke capabilities, units/facets/ranges, nullability and sensitivity labels.
- Rust Extension Registry: typed extension points for driver, point, alarm, history, schedule, graphics and template behaviors.
- HTML Field Editor Registry: editor selected by trusted Rust property schema, never by arbitrary browser-supplied type name.
- Property Sheet supports single selection and multi-selection; unsupported fields are explicitly shown as unavailable, never guessed.
- Context menus are generated from server-authorized commands and capabilities. Every visible action must have a real command path and failure state.

Do not reproduce Java permission names. Implement AVIC RBAC and object/slot scopes in Rust.

## 5. Workbench and navigation

Niagara evidence:
- `bajaui-wb`: menu, menu bar, toolbars, tree, panes, tables, widgets, dialogs, events, file navigation and layouts.
- `bajaux-rt` / `bajaux-ux`: Open Web UI Architecture and Workbench ORD target resolution.
- `webEditors-ux`: property sheets, field editors, User/Role and permission editor agents.
- `hx-wb`: Hx views, property sheets, navigation, tables, graphics widgets and responsive profiles.

AVIC Workbench target:

- classic compact menu row, toolbar, project locator/breadcrumb;
- left dock with Nav and Palette panes; draggable divider and saved width;
- one central tabbed workspace with multiple views of one object;
- bottom Inspector / Watch / Console / Validation / Events / Jobs dock;
- RU/EN, keyboard navigation, context menus and row action menu;
- no permanent right-hand navigation rail;
- compact rectangular controls, restrained blue-grey Workbench chrome, light theme first and a separate dark theme;
- project tree: Project → Application/Station → Network → Driver → Device/Controller → Points; additional folders for FBD, Graphics, History, Alarms, Schedules, Users, Services and Files;
- each tree row exposes only actions supported by its Rust capability/command API;
- no demo values or placeholder actions represented as implemented.

The previous interface must not dictate the new design. Retain verified Rust contracts and domain logic; replace the presentation shell where it conflicts with the approved Niagara-like Workbench target. Delete obsolete UI only after replacement routes and browser acceptance are established.

## 6. FBD / WireSheet

Niagara evidence:
- `wiresheet-wb`: WireSheet, pane, canvas, pin pad, thumbnail, PDF support.
- `control-rt`: writable points, Boolean/Numeric/Enum/String points, totalizers, triggers, override types.
- `kitControl-rt`: registered logic, math, timer, conversion, energy and HVAC component classes.
- `kitControl-ux`: JS type extensions and UX editors.
- `kitControl-wb`: specialized field editors.
- `kitIo-rt/ux/wb`: TabularConversion runtime/editor integration.

AVIC requirements:

1. Extensible Rust Block Type Registry. Each block type has stable ID/version, typed input/output ports, parameter schema, state schema, execution class, quality propagation policy, resource budget and migration policy.
2. Canonical FBD Graph with stable block/port/connection IDs, pages as presentation grouping, graph-wide execution semantics.
3. Compiler validates missing/duplicate IDs, port existence, type/unit compatibility, cycles, combinational order, stateful feedback, dependency availability and resource budgets.
4. Compiler emits versioned Canonical FBD IR. Runtime treats IR as untrusted and revalidates/recompiles before execution.
5. Rust Station Runtime is the only production FBD executor. UI canvas is not an execution engine.
6. Typed signals carry value, quality, source/receive/server timestamps, sequence, generation, source identity and artifact identity.
7. Block families to implement incrementally: constants; logic; comparisons; math; type/status conversion; timers/delays/one-shot; latches/switches/mux; counters/totalizers; HVAC sequence/lead-lag/raise-lower; energy optimization; alarm algorithms.
8. Port drag/drop from tree and palette, wire routing, selection, property inspector, diagnostics, online value/quality overlay and safe simulation.
9. Simulation is isolated from live outputs; no physical write unless an authorized command path exists.
10. FBD save/load is revisioned and atomic. Deployment publishes the compiled artifact, not browser state.

XML confirms class registrations, not full Niagara algorithms, slot defaults or all port schemas. Exact parity requires source-level/reference behavior tests.

## 7. Graphics / PX / mnemoschemes

Niagara evidence:
- `gx-rt`: Brush, Color, Font, Image, geometry (Ellipse, Line, Polygon, Rect), Point, Size, Transform.
- `gx-ux`: graphics JavaScript build integration.
- `gx-wb`: ImageDecoder.
- `pxEditor-wb`: Px editor, drawing tools, sidebars, layer sheet, binding/property editors, widget creation, ORD transforms and templates.
- `hx-wb`: HxPx views, bindings, graphics widgets, layout panes, buttons, tables, navigation and responsive views.
- `web-rt`: WebServer, WebService, servlet, login, profiles, file upload/download and JavaScript build integration.
- `template-rt/wb`: template model, PX template editor, IO/config/relation editors and deployment jobs.

AVIC requirements:

- Rust Graphics Model stores page size, background, layers, z-order, geometry, widget type, typed properties, bindings and template references.
- SVG is the primary scalable symbol/document format; sanitize imported SVG, reject scripts/external network references and unsafe URL/event attributes.
- HTML5/SVG renderer reads canonical graphics documents and live Runtime subscriptions.
- Graphics Editor provides palette, canvas, selection, alignment, z-order, layers, zoom/pan, undo/redo, inspector, bindings, page links and preview.
- Widget types include static text/image/shape; bound value/status; buttons/toggles/sliders; alarm summary; history chart; schedule view; navigation links; equipment symbol; reusable template.
- Binding Engine resolves typed Rust object references and property paths, validates data type and permissions, subscribes to Runtime updates and renders value/quality/state.
- Published operator pages use the same canonical Graphics Model with stricter read/write scopes and no engineering-only controls.
- SVG library is modular and user-extensible; adding symbols must not require core rewrites.
- HVAC/AHU/ITP symbol families are libraries/templates, not hard-coded runtime logic.

`gx-rt` does not establish a full page editor. The Px/Hx module evidence provides the editor/widget integration map.

## 8. Driver and Point architecture

Niagara evidence:
- `driver-rt`: DeviceNetwork, Device, DeviceFolder, PointFolder, ProxyExt, conversion, tuning policies, poll scheduler, load/import/export, alarm/history/schedule extensions.
- `driver-ux/wb`: conversion editors, device/point managers, archive and import/export managers.
- `niagaraDriver-rt/wb`: station/network, station worker/discovery, remote point proxies, user/file/history/schedule sync and remote views.
- `niagaraVirtual-rt/wb`: virtual gateway/station/components, typed point wrappers, cache, snapshots and virtual views.
- `fox-rt`: station sessions and data/query/file/user channels; remote history and alarms are integrated through session agents.
- `systemIndex-rt`, `niagaraSystemIndex-rt`, `systemDb-rt`: local/system/network indexing and a distinct System DB.

AVIC requirements:

- Rust canonical model: PhysicalNetwork, ProtocolChannel, DriverInstance, Device, Point, PointOwner, PointBinding and typed protocol configuration.
- Rust owns poll scheduling, point quality, stale/freshness, write policies, conversion registry, discovery job state, import preview, identity resolution and command admission.
- C worker owns protocol stacks and field I/O only; no durable project/history store and no UI or FBD logic.
- First production driver priorities: BACnet/IP and Modbus TCP; then BACnet MS/TP and Modbus RTU with real OS serial-port leases. Keep BACnet MS/TP as its own worker.
- Read and write are separate acceptance gates. A Worker ACK is not physical readback; readback returns through Point/Signal Runtime.
- Discovery defaults to bounded/read-only. Import preview, identity confidence and collisions are explicit. No automatic field write, time sync or driver activation during import.
- Virtual points use the same typed Point Runtime contract but retain explicit origin and source identity.
- Remote station points retain remote station identity, quality, timestamps, sequence and connection status.
- Supervisor alone acquires/revokes OS port/process leases; no worker may bypass generation fencing.

## 9. History, alarms, schedules and charts

### History
Niagara evidence: `history-rt/ux/wb` exposes typed records, COV/interval collection, history IDs/groups, local DB, recovery recorder, queries, rollups, audit/log services, charts/tables and export managers.

AVIC:
- separate Rust History Collector and durable History Store;
- typed value + quality + source/receive/server timestamps + sequence;
- COV and interval collection, active periods, capacity/full policy, rollover and retention;
- crash recovery, bounded queues, query by time/delta, grouping, rollup and export;
- HTML History Manager, Trend Viewer, Table, Live Trend and report views.
- Historian is asynchronous and cannot block Station Runtime scan.

### Alarms and Events
Niagara evidence: `alarm-rt/ux/wb/se` includes Alarm DB/records/classes/priorities, offnormal/fault algorithms, transitions, acknowledger, recipients, console, details, reports, portal, PDF and optional printer recipients.

AVIC:
- distinct Alarm, Event and Audit streams;
- Rust Alarm State Machine, Alarm Store, class/priority, source extension, fault/offnormal transitions;
- acknowledgement is separate from source condition;
- deduplication, transition journal, notes, recipients/routing/escalation, remote alarm federation and operator portal;
- separate read/write permissions for console, maintenance, acknowledge and configuration.
- delivery failures cannot block control scan.

### Schedules
Niagara evidence: `schedule-rt/ux/wb` includes weekly, calendar, composite, custom, date/range, enum/numeric/string, trigger and reference schedules; specialized weekly/calendar/trigger web views and Workbench widgets.

AVIC:
- Rust typed Schedule Model, timezone-aware evaluator, validator, next-change calculation, snapshots and persistence;
- weekly schedules, annual/calendar exceptions, special events, trigger schedules, references and virtual schedules;
- DST/timezone tests; deterministic precedence and conflict rules;
- scheduler emits intent only. Every physical action passes Command Ownership.
- HTML editors: 24-hour weekly grid, calendar, special events, trigger editor, schedule inspector and operator view.

### Charts and dashboards
Niagara evidence: `chart-rt/wb` has axes, chart types, bindings to values/collections, legends, pan controls, PDF/Hx panes; `dashboard-rt/ux/wb` has DashboardService, DashboardPane, PDF and Hx/PX views.

AVIC:
- chart config is a canonical model with series, source binding, axis, unit, time range and update policy;
- HTML renderer supports line/area/bar/pie, continuous/discrete axes, legend, pan/zoom/cursor and live updates;
- dashboard has independent service/model/editor/viewer/export and permission scopes.

## 10. Templates and reusable libraries

Niagara evidence: `template-rt/wb` includes template file/config/relation/value models, Workbench manager, template IO editor, PX editor and deploy/upgrade jobs.

AVIC:
- versioned templates with parameter schema, typed IO, dependencies, relations and migration;
- templates can instantiate HVAC equipment, FBD subgraphs and graphics pages;
- physical point binding is explicit at instantiation/commissioning, not silently copied from a template;
- template install/upgrade is transactional and produces an audit record.

## 11. Security, users, licensing and platform

Niagara evidence in supplied manifests: `web-rt` includes login/auth handler/profile/user configuration and password/file RPCs; `webEditors-ux` includes UserManager, RoleManager, permission editors, password/authentication/profile editors; `hx-wb` includes responsive profiles and view-specific field editors.

AVIC:
- Rust IdentityStore, User/Role/Assignment, Installation/Project/Station scopes, object/category/slot permissions and server-side enforcement.
- Sessions are opaque, revocable, bounded by idle/absolute expiry; CSRF and Origin validation occur in trusted HTTP host.
- No hidden master/developer backdoor. Break-glass is explicit, time-limited, audited and policy controlled.
- SecretStore is separate from project config and uses authenticated encryption; no secrets in exported Station artifacts.
- Offline signed Host-ID license, installation binding, revocation strategy and point entitlements; point accounting based on active function usage, not raw discovered count.
- Published operator pages, engineering Workbench and administration have separate capability profiles.
- Backup/restore, diagnostics, time manager, certificates and package/module signing are first-class product areas.
- Niagara manifests do not prove AVIC license policy; the license rules above are product requirements, not reverse-engineered facts.

## 12. Web runtime and operator pages

Niagara evidence: `web-rt` WebServer/WebService/Servlet, profiles, login templates, auth handlers, RPCs and file operations; `hx-wb` maps Px views and widgets into Hx/operator representations.

AVIC:
- Rust authenticated Web Host and API gateway, same-origin browser API, CSP, CSRF/Origin checks, session lifecycle and audit.
- Engineering Workbench is separate from published operator portal but shares object IDs, Graphics Model and runtime subscriptions.
- Responsive operator profiles; read-only by default; explicitly authorized controls use typed commands.
- File upload/download is scoped, size-limited, audited and never grants arbitrary filesystem access.

## 13. AI integration

AI is an engineering assistant, not an authority:
- Rust exposes typed, scoped proposal APIs for network configuration, point mapping, FBD graph changes, graphics/page bindings and deployment plans.
- AI produces a proposed change set with diff, validation report, dependencies and risk summary.
- A human with permission approves the change; Rust revalidates current revisions and executes commands.
- AI cannot directly invoke C Workers, bypass Command Ownership, reveal secrets or deploy unapproved physical commands.
- No Python runtime or hidden agent sidecar.

## 14. Module map and dependency order

| AVIC module | Responsibility | Depends on |
|---|---|---|
| `avic-model` / Engineering Core | IDs, schemas, object model, revisions, validation, repository | none |
| `avic-type-registry` | type/slot/extension/block registries | model |
| `avic-command-core` | commands, authz hooks, CAS, idempotency, audit | model, security |
| `avic-fbd-compiler` | graph validation and Canonical IR | model, type registry |
| `avic-station-runtime` | FBD execution, points/signals, scan, command ownership | IR, worker SDK |
| `avic-supervisor` | process lifecycle, leases, watchdog, fencing | host IPC, worker SDK |
| `avic-worker-sdk` | versioned Data/Control IPC and identity contracts | shared schemas |
| C Workers | BACnet/Modbus field protocol I/O | C SDK |
| `avic-history` | collection, storage, queries, rollups | event/signal contract |
| `avic-alarm` | state machine, persistence, routing | event/signal contract |
| `avic-scheduler` | timezone evaluator, schedule intent | model, command core |
| `avic-graphics` | page/layer/widget/binding model | model, type registry |
| `avic-web-host` | authenticated API, operator publishing | security, model/runtime |
| `avic-workbench` | HTML5 shell and editors | web-host API |
| `avic-template` | reusable templates and migration | model, graphics, FBD |
| `avic-license` | offline signed entitlements | identity/host identity |
| `avic-deployment` | Station Artifact, stage/activate/rollback | compiler, runtime, supervisor |

This is a logical module map. It does not require splitting every responsibility into a separate Cargo crate immediately; crate boundaries must follow actual dependency direction and compilation needs.

## 15. Vertical acceptance scenarios

1. **BACnet point to operator graphic:** discover read-only → review identity → import point → show in tree → bind to SVG widget → live value/quality/timestamps update.
2. **Point through FBD:** import point → drag into graph → connect typed blocks → compile → deploy artifact → Runtime evaluates → output is visible; physical write remains blocked until Command Ownership and readback gates pass.
3. **Modbus write/readback:** read holding register → issue authorized command → C Worker ACK/NACK → separate readback → verify physical value and quality.
4. **Alarm lifecycle:** point transition → alarm record → console → acknowledge → source remains active until condition clears → history/audit record.
5. **Schedule lifecycle:** weekly/calendar rule → evaluate timezone/DST → emit intent → Command Ownership resolves → Runtime/worker path executes only if authorized.
6. **Offline controller:** deploy signed artifact → disconnect Workbench/network → station scan/history/alarm continue under local policy → reconnect and reconcile without stale generation.
7. **Role isolation:** engineer edits model; operator reads published page; unauthorized write denied server-side and audited.
8. **Backup/restore:** create backup → verify digest → restore into isolated staging → validate IDs/dependencies → explicit activation.

## 16. Evidence and readiness policy

Each compliance row must contain:
- Niagara source manifest/manual section and exact observed facts;
- AVIC requirement and owner;
- dependency IDs;
- code paths and exact commit SHA;
- unit/integration/fault/browser/acceptance test paths and successful run IDs;
- F / I / A score and calculated readiness;
- explicit limitations and next blocking dependency.

Use three independent dimensions:
- F — functional source implementation;
- I — integration through the real contracts and vertical workflow;
- A — acceptance on exact HEAD and supported OS targets.

Readiness = F × 0.40 + I × 0.30 + A × 0.30. A test source without a successful run does not increase A. A mock browser test does not prove live Rust Host integration. Draft PR code does not increase main readiness; it may be tracked separately as branch evidence.

## 17. Implementation sequence

**Phase 0 — architecture and evidence**
- reconcile current branch/PR heads and all ADRs;
- update the single master Niagara matrix from exact code and CI evidence;
- create a traceable module/feature registry from the supplied manifests;
- mark unknown Niagara internals as unknown, not guessed.

**Phase 1 — engineering model and Workbench foundation**
- verify the Rust workspace and current canonical Project/Station/Network/Device/Point/FBD/Graphics contracts;
- build the new Niagara-like HTML Workbench shell over the authenticated Rust API;
- retain verified backend/runtime code, replace the rejected presentation shell;
- implement real tree navigation, inspector and command registry before adding visual-only screens.

**Phase 2 — FBD and graphics**
- complete type/port/extension registries;
- expand compiler and block families using verified schemas;
- implement Graphics Model, SVG renderer, bindings and editor;
- connect a single point end-to-end to both FBD and a page.

**Phase 3 — protocols and operations**
- BACnet/IP + Modbus TCP read/discovery/point import;
- BACnet MS/TP + Modbus RTU with real serial lease and OS lifecycle;
- alarms, history, trends, schedules and dashboards as isolated services.

**Phase 4 — security and deployment**
- users/roles/slot/object permissions, sessions and audit;
- licensing, Station Artifact, backup/restore, package signing;
- PC/controller parity and offline operation.

Every phase is gated by Linux + Windows builds/tests where supported, browser acceptance, fault injection and the vertical scenarios above. No phase is complete because its documentation is complete.

## 18. Known manifest limitations

- `wiresheet-wb` confirms the editor canvas/pane/pin-pad family, not every Niagara block port or compiler rule.
- `kitControl-rt` confirms registered component classes, not all algorithms, slots or default values.
- `gx-rt` is a geometry/graphics foundation, not a complete PX editor.
- `hx-rt` was not supplied and is unavailable in the user's module set; do not block AVIC design on it.
- `chart-ux` was not supplied; use the studied `chart-rt` + `chart-wb` evidence without inventing chart-ux types.
- User/security module filenames beyond the observed `web-rt` and `webEditors-ux` types must be discovered from the actual module inventory, not guessed.
- Module dependencies indicate integration availability, not proof that every listed subsystem is invoked at runtime.

**Decision:** this document defines the new AVIC target architecture derived from the supplied Niagara documentation. Implementation and readiness remain governed by exact code, CI and acceptance evidence.
