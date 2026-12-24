# BACnet Server — global Niagara integration architecture

## Baseline and evidence boundary

This integration map is derived from the supplied Niagara 4.7 ZIP extraction artifacts:
- `bacnet-rt.jar` 4.7.110.26: 759 entries, 696 classes, 312 declared Baja types.
- `bacnet-wb.jar` 4.7.110.26: 191 entries, 157 classes, 41 declared Baja types.
- `bacnet-ux.jar` 4.7.110.32: 149 entries, 45 classes, 44 declared Baja types.
- Separate `bacnetUtil-rt`, `bacnetAws-*`, `bacnetOws-*` and migrator module families are present.
- The full archive inventory contains 81 JAR modules.

The ZIP inventory proves type families, module boundaries and declared manager surfaces. It does not by itself prove every Java runtime algorithm. AVIC implements native Rust/C equivalents and must verify behavior with protocol tests; it does not port Java implementation line by line.

## Main functional blocks and their ownership

| Block | Niagara source families | AVIC owner | Required connection |
|---|---|---|---|
| 1. Stack / transport | `BBacnetServerLayer`, `BBacnetStack`, `BBacnetTransportLayer`, IP/Ethernet/MS/TP link layers | C BACnet Worker; Rust Supervisor lifecycle | Worker startup → datalink → NPDU/APDU dispatch → bounded response path; generation/epoch fencing from Supervisor |
| 2. Network topology | `BNetworkPort`, `BBacnetNetworkLayer`, router table/entries, BDT/FDT and foreign registration | Rust network configuration; one C BACnet Worker Network Layer for IP + multiple MS/TP links | Local port identity, DNET route selection, Who-Is/I-Am, IRT/portInfo, route status/aging, source SNET/SADR, bounded transit queue and route cleanup are implemented in the single Worker; BBMD BDT/FDT management, foreign-device registration/TTL/expiry and independent multi-port interoperability remain open |
| 3. Export object model | `BBacnetExportTable`, `BBacnetExportFolder`, `BIBacnetExportObject`, `BObjectHandler`, point/file/schedule/history/event descriptors | Engineering Core + Station Runtime | Descriptor registries → folder hierarchy → cross-family uniqueness → Device Object Object_List → property projection |
| 4. Core property services | ReadProperty, RPM, single WriteProperty, WPM gate, arrays, priority array, error responses | C APDU codec; Rust Station/Host command authority | C strict decode → authenticated worker ingress → Station snapshot/principal → Rust validation → Host point command/readback → durable projection/audit → C ACK/Error; WPM is rejected before side effects until atomic multi-point execution exists |
| 5. Discovery and client-side managers | Device/Point/Config discovery jobs, Learn tables, polling/worker pool | Rust jobs/manager contracts and client Worker | Discover → Learn staged results → capability-aware RPM fallback → Add/import commit → live proxy bindings → polling scheduler |
| 6. COV | `BIBacnetCovSource`, `BBacnetCovWorker`, COV subscription types | Rust subscription/publish/lease queue and fenced owner commands; C APDU/datalink transport | Subscribe/cancel → Station registry → source revision evaluation → Station-wide lease claim → Worker frame adapter → Notification APDU → confirmed ACK or successful unconfirmed send → complete/fail lease → baseline commit; expiry/retry/WAL |
| 7. Files | `BBacnetFileDescriptor`, `FileHandler`, AtomicReadFile/AtomicWriteFile, File Export Manager | Rust Station FileStore; C APDU codec | File manager binding → durable descriptor/content/audit → APDU stream read/write → Rust CAS commit → ACK/Error |
| 8. Calendar / Schedule | Calendar, Schedule and Dynamic Schedule descriptors; import/export managers | Rust typed resource/runtime tables; C service codecs | CalendarEntry evaluation → Schedule effective program → Station local-time evaluation → command/priority/audit path → ReadProperty and schedule wire services |
| 9. History / Trend Log | TrendLog, TrendLogMultiple, History Import, Niagara Log Export, record families | Rust history buffers/store; C ReadRange codec | Point/history ingest → bounded records → ReadRange by position/sequence/time → ACK segmentation/limits → import/export workflows |
| 10. Events / alarms | EventEnrollment, NotificationClass, EventHandler, EventProcessor, HashedEventBuffer | Rust event state/recipient/audit engine; C Event APDU | Source value/quality → event algorithm/state transition → Notification Class recipients/schedule → EventNotification → ACK/ack-required state |
| 11. Virtual objects | Virtual Gateway/Object/Property and VirtualPropertyWrite | Rust virtual object registry and write authority; C services | Gateway object list → virtual property projection → read/write request → Rust authorization/audit → source Station point |
| 12. Overrides / operations | bacnetUtil device/service/APDU/RPM/segmentation overrides, worker pool, poll order, metrics/tap/wiretap | Rust policy/config/metrics; C runtime counters | Effective capability/override precedence → APDU/RPM planning and poll scheduling → bounded worker pool → bytes/messages/latency/error metrics |
| 13. Workbench / UX | bacnet-wb managers, bacnet-ux editors, separate AWS/OWS UX/WB | HTML5/JS engineering UI over Rust APIs | Manager actions and row models → authorized Rust commands/jobs → progress/results → tree/table/editor bindings; UX must not become protocol authority |
| 14. Separate product families | `bacnetAws-rt/wb/ux`, `bacnetOws-rt/wb/ux`, migrator | Separate feature namespaces and managers | Keep AWS and OWS object types, commands, history and UI separate from core BACnet; explicit migration adapters only |

## Cross-block execution graph

```text
Niagara-derived model + Station bindings
                  |
                  v
       Rust Export / Resource Registry
       |        |       |       |
       |        |       |       +--> Events / Notification Class
       |        |       +----------> Schedule / Calendar
       |        +------------------> History / File Store
       +---------------------------> Points / Virtual Objects
                  |
                  v
       Rust Station Runtime + Authority
       |  generation/epoch, RBAC, audit, WAL,
       |  priority arbitration, queues, schedules
       |
       +---- Read/RPM/WriteProperty dispatcher (WPM fail-closed gate)
       +---- COV evaluation / delivery leases
       +---- Event state / recipient scheduler
       +---- History ingest / ReadRange source
       +---- File CAS / durable store
                  |
          authenticated Worker IPC
                  |
                  v
       C BACnet Worker (protocol only)
       APDU decode/encode, NPDU, TSM, datalink,
       invoke-ID, ACK/Error/Reject/Abort, segmentation
                  |
                  v
       BACnet/IP peers, BBMDs, routers and devices

       Rust HTML5/JS Workbench managers
       call the same Rust jobs/commands; they do not
       bypass Station authority or call protocol code directly.
```

## Current PR #285 connection audit

The following is a conservative code-path audit, not a completion claim:

- **Connected in code at least partially:** Device/Object_List and typed export descriptors; ReadProperty/RPM; single WriteProperty C APDU → Rust Station Owner → bounded Host Owner submission → downstream ACK/readback → durable Station projection/write-audit commit → C SimpleACK; active BACnet priority is propagated from the APDU and APDU retransmits are fenced by peer/invoke/payload/generation/epoch cache. WritePropertyMultiple is registered at C ingress but Rust rejects it before point mutation until atomic multi-point admission/dispatch/readback/audit exists. COV SubscribeCOV/SubscribeCOVProperty ingress to Rust RPC; Station-owned COV subscriptions, evaluation, queue and delivery leases; COV notification APDU encoder; File Export descriptor/Station durable FileStore and AtomicReadFile/AtomicWriteFile bridge; ReadRange/Trend Log codec and Station history buffer; Calendar/Schedule models and evaluation; Notification Class/Event Enrollment engineering descriptors.
- **Not yet one closed end-to-end path:** single WriteProperty still requires Linux/Windows CI and independent BACnet client round-trip/fault-injection proof; WritePropertyMultiple requires atomic multi-point Host admission, execution, independent readback and all-or-nothing durable audit before it can be enabled. Outbound COV lease RPC and C Worker claim→typed notification conversion→datalink send→Station complete/fail loop still require end-to-end network interoperability tests, durable WAL restart recovery and fault-injection for lease expiry/duplicate ACK/Worker restart; Event state evaluation and EventNotification/acknowledgement; Schedule value application through Station command authority; full History ReadRange segmentation and durable ingest; BBMD BDT/FDT and router/DNET lifecycle; full file manager discover/import/export workflow and independent file-client tests; virtual object services; override precedence/metrics/wiretap; Device/Point/Config manager UI and full 18-column Point Manager parity; AWS/OWS separate manager/service coverage.
- **Not implied by an existing model:** a Rust descriptor, manager catalog entry or codec test does not mean the corresponding network service is externally reachable.
- **No false capabilities:** Device Object Services_Supported, segmentation and COV capabilities must not advertise a service until its handler, state machine, errors and interoperability tests are operational.

## Parallel implementation lanes

The work is split by bounded ownership so teams/changes can proceed concurrently without creating competing authorities:

| Lane | Scope | Hard dependency / integration contract |
|---|---|---|
| A — Network fabric | local ports, router/DNET tables, BBMD BDT/FDT, foreign-device registration and forwarding | Transport API and immutable network configuration; no Station object-model ownership |
| B — Core object services | ReadProperty/RPM/WriteProperty, WPM gate, arrays, priority array, error mapping, object create/delete | Shared export snapshot, capability registry, trusted Station principal and audit transaction; WPM requires atomic multi-point Host transaction |
| C — COV delivery | subscription validation, source evaluation, lease claim, confirmed/unconfirmed APDU send, ACK/retry/WAL | Station delivery lease API + dedicated authenticated worker-initiated RPC direction; never reuse inbound-client source authorization |
| D — Resource services | File AtomicRead/Write, Calendar/Schedule, TrendLog/ReadRange, imports/exports | Separate versioned resource registries; Station store/command/history adapters; bounded codecs |
| E — Events and virtual objects | event algorithms, Notification Class, Event Enrollment, EventNotification/ACK, Virtual Gateway/property read/write | Shared typed source snapshots, event/recipient scheduler, Rust command/audit boundary |
| F — Managers and UX | Device/Point/Config, BDT/FDT, File, Schedule, History, Log Export, Writable Slots, Virtual Property, separate AWS/OWS managers | Rust command/job APIs and common row/action schemas; HTML5/JS only, no direct protocol authority |
| G — Operations | Niagara override precedence, polling/worker pool, metrics, wiretap and capability reporting | All lanes publish typed capability/health/metric contracts; no duplicate policy engines |

**Integration checkpoints shared by all lanes:**
1. Every request is bound to Station ID, generation, worker ID/epoch, transport endpoint, service, correlation and deadline.
2. Every mutable operation crosses Rust authorization and audit; C Worker never chooses principal or commits data.
3. Each lane publishes a small typed API/contract and contract tests before integration; no private duplicate descriptor or object identity.
4. Integration branches rebase against current PR head and preserve separate ownership. Do not mix unrelated driver work into this BACnet PR.
5. The common acceptance suite runs Linux + Windows, pinned simulator + independent client, malformed/error/timeout/restart cases.

The lanes can be implemented concurrently, but their final wire activation is gated by the shared contracts and capability truthfulness. A manager UI may be built while its backend is incomplete only if unavailable actions are visibly disabled and cannot create dead paths.

## Closure gates and dependency order

1. **Foundation gate:** one immutable Station export snapshot, cross-family Object_List/property projection, exact generation/worker-epoch fencing, trusted ingress, strict codecs and common BACnet error mapping.
2. **Core services gate:** ReadProperty/RPM and single WriteProperty including priority arbitration, authorization, readback and audit; independent client tests. WPM remains disabled until atomic multi-point Host execution, independent per-point readback and all-or-nothing audit are proven.
3. **Transport/network gate:** local-port identity, route table and DNET forwarding, BBMD BDT/FDT, foreign-device TTL/expiry, TSM and segmentation policy.
4. **Resource gate:** File stream access and CAS durability; Schedule/Calendar evaluation and command application; History ReadRange/time/sequence and persistence.
5. **Event/COV gate:** source change evaluation, Notification Class/Event Enrollment state, recipient schedule, COV confirmed/unconfirmed delivery, ACK correlation, retries and restart recovery.
6. **Manager gate:** Device/Point/Config, BDT/FDT, File Export, Schedule Import/Export, History Import, Niagara Log Export, Writable Slots, Virtual Property, separate AWS/OWS managers; permissions, progress, cancellation and atomic commits.
7. **Operations gate:** Niagara utility overrides, worker pool/poll order, metrics and wiretap.
8. **Interoperability gate:** independent BACnet clients/simulators on Linux and Windows; positive, negative, malformed, timeout, restart, load and multi-peer tests.

## Hard invariants

- Rust is the only owner of Station state, identity, authorization, command authority, priority arbitration, audit, subscriptions, resource lifecycle and durable data.
- C is BACnet protocol I/O only; it cannot invent principals or commit Station writes.
- All worker RPCs bind Station ID/generation, worker ID/epoch, sequence/correlation, invoke ID, service and deadline.
- Object identity is object type + instance; property identity additionally includes property ID and optional array index.
- Preserve BACnet Error, Reject, Abort and RPM/WPM per-item errors.
- No service/capability advertisement before its complete handler and lifecycle are verified.
- No Python product/runtime/test/harness/CI dependencies.
- OWS/AWS remain separate feature families; they are not silently folded into core BACnet.
- Readiness is promoted only from code, tests and independent interoperability evidence.

## Source artifacts

- `BACnet_extraction_report.md`
- `module_inventory.csv`
- `bacnet_types_and_classes.json`
- `BACnet-Niagara-Global-Parity-Matrix.md`
- `BACnet-Network-Point-Discovery-COV.md`
- `BACnet-Schedule-History-Export.md`
- `bacnet-file-handler-parity.md`
