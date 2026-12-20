# BACnet — global Niagara 4.7 parity matrix

## Scope and evidence

Baseline: supplied Niagara 4.7 ZIP, principally `bacnet-rt` 4.7.110.26 and the related `bacnet-wb` / `bacnet-ux` 4.7 module family. The extraction report inventories 81 JAR modules. The BACnet runtime inventory includes 312 declared Baja types in `bacnet-rt.jar`; the archive also contains Workbench, UX, utility, OWS and AWS module families.

This is a behavior/contract crosswalk, not a Java-to-Rust source port. A type declaration proves that a Niagara surface exists; it does not prove its complete runtime algorithm. Status below is deliberately conservative. The original matrix baseline was PR #278 commit `b6714a1db2ef75112e1f999bd3d6b44371560191`; subsequent implementation notes are recorded below.

Status vocabulary:
- **Modelled** — Rust data contract/validation exists; no claim that BACnet service is externally usable.
- **Partially wired** — some APDU/RPC/runtime path exists, but required lifecycle or protocol behavior remains open.
- **Not closed** — no complete implementation/evidence was found in the reviewed PR.
- **Separate product surface** — Niagara has a distinct manager/module family; it must not be hidden inside another manager or treated as complete because its runtime data type exists.

## Global integration architecture

The subsystem dependency graph, ownership boundaries, current end-to-end connection audit and closure gates are consolidated in [BACnet-Server-Integration-Architecture.md](BACnet-Server-Integration-Architecture.md). Use that document together with this matrix: the architecture map describes how subsystems must connect; this matrix records Niagara evidence and per-subsystem parity status.

## Global subsystem matrix

| Niagara subsystem / archive evidence | AVIC owner and reviewed implementation | Status and remaining closure |
|---|---|---|
| BACnet server stack: `BBacnetServerLayer`, `BBacnetStack`, `BBacnetTransportLayer` | C BACnet/IP worker owns APDU/datalink; Rust Supervisor owns process, identity and lifecycle | **Partially wired.** Listener and request path exist. Independent BACnet/IP client interoperability and full service lifecycle remain acceptance gates. |
| BACnet network / ports: `BNetworkPort`, `BBacnetNetworkLayer`, `BBacnetRouterTable`, `BBacnetRouterEntry` | Rust network/port model; C worker transport | **Not closed.** Need distinct local-port identity, DNET route table, route freshness/status, router discovery/forwarding, pending-DNET queue, busy/reject/disconnect states and port-owned route cleanup. Do not equate local network number with local port ID. |
| BACnet/IP broadcast management: `BBroadcastDistributionTable`, `BdtEntry`, `BForeignDeviceTable`, `BFdtManager`, `ForeignDeviceRegistration` | Rust configuration and lifecycle; C BACnet/IP transport | **Not closed.** BBMD BDT management, FDT registration/TTL/expiry and forwarding need independent implementation and network tests. |
| Device Manager: `BBacnetDeviceManager`, `BBacnetNetwork`, `BBacnetDeviceFolder`, device discovery jobs | Rust engineering manager and Station model; C worker performs BACnet discovery transport | **Partially wired.** Do not treat Who-Is/I-Am as a complete Niagara Device Manager. Add manager actions, device add/import, address/instance conflict handling, status and permission bindings. |
| Point Manager / proxy points: `BBacnetPointManager`, `BBacnetPointDeviceExt`, `BBacnetProxyExt`, typed proxy extensions and tuning policy | Rust point/proxy model and scheduler | **Partially wired.** Discovery and identity foundations exist; verify full 18-column Niagara Point Manager table, row actions, bindings, permissions, add/import behavior and proxy lifecycle field by field. Canonical proxy identity must include device, object type/instance, property ID and optional array index. |
| Config Manager: `BBacnetConfigManager`, `BBacnetConfigDeviceExt`, `BBacnetConfigFolder` | Rust configuration object model and commands | **Not closed.** Analog/Binary/Multi-state, Calendar, Schedule, Notification Class, Event Enrollment, File, Program, Trend Log and Group configuration objects need full CRUD, property validation, manager workflows and protocol visibility. |
| Discovery: `BBacnetDiscoverDevicesJob`, `BBacnetDiscoverPointsJob`, `BBacnetDiscoverSchedulesJob`, `BBacnetDiscoverTrendLogsJob`, `BDiscoveryPoint` | Rust discovery orchestration; C BACnet client requests | **Partially wired.** Preserve RPM capability fallback to individual ReadProperty, partial per-property errors, unknown-property generic decode, array index 0 length semantics and one-based element identity. Discovery must not silently create Station points or infer writability. |
| ReadProperty / ReadPropertyMultiple | Rust export/property authority; C APDU decode/encode | **Partially wired.** Typed property projection and handlers exist. Need full standard-property coverage, per-item RPM error semantics, segmentation/maximum APDU handling and independent client acceptance. |
| WriteProperty / WritePropertyMultiple and priority arbitration | Rust command authority, priority array, authorization/audit; C APDU transport | **Partially wired.** Atomic Rust transaction and priority arbitration contracts exist. Close complete BACnet error mapping, supported property/index semantics, relinquish/default behavior and network-level write/readback tests. |
| COV: `BBacnetCovWorker`, `BIBacnetCovSource`, `BacnetCovSubscription` | Rust subscription/revision authority and delivery leases; C worker transport | **Partially wired.** Subscription model and bounded/coalescing queue plus lease/recovery model exist. The C Worker now has pinned-stack Confirmed/Unconfirmed COV Notification APDU encoders with a service-request round-trip fixture. Station queue now has bounded retry backoff, attempt counting and owner-loop recovery of expired delivery leases. Station now exposes fenced owner-thread claim/complete/fail lease commands for the admitted BACnet Worker, and the queue can claim across subscriber endpoints while retaining the Station-issued destination. The dedicated COV delivery RPC now has separate request/response frame kinds, generation/epoch correlation, and Linux UDS plus Windows Named Pipe dispatch into the fenced Station owner commands. The C Worker now polls the dedicated Station COV lease RPC, validates the lease shape, converts subscriber IPv4 endpoint + object/property identity + remaining lifetime + supported scalar value kinds (Null/Real/Boolean/Unsigned/Signed/Text) into BACNET_COV_DATA, and sends via the pinned BACnet/IP datalink transport. Unconfirmed completion is emitted only after datalink send success; confirmed completion waits for the matching SimpleACK, while Error/Reject/Abort/TSM timeout return a failure event. The idle loop drains events back to Station and keeps the Worker alive through transient RPC failures. Still missing: Linux/Windows CI confirmation for this pump and the new strict Rust-serde COV value codec test target, end-to-end confirmed invoke-ID/ACK/Error/Reject/Abort/timeout tests, durable WAL restart recovery and independent BACnet/IP network round-trip tests. The COV Worker now retains completion/failure events locally until Station acknowledges the settlement RPC, and malformed leases with a valid delivery ID are failed immediately rather than waiting for lease expiry. Enforce COV-source capability and property eligibility; baseline advances only after confirmed ACK or successful unconfirmed send. |
| Export model: `BBacnetExportFolder`, `BBacnetExportTable`, `BIBacnetExportObject`, point descriptors | Rust versioned export registry and Station bindings | **Modelled / partially wired.** Object IDs/names, folder hierarchy, typed descriptors and Device Object/Object_List projection exist. Dynamic object create/delete must be an authorized durable Station command and visible on the wire before parity is claimed. |
| Writable slots editor / tuning policy | Rust export configuration and priority model | **Modelled.** Niagara Workbench editor and tuning-policy UI/actions are not established by the runtime model alone. |
| File Export Manager and File service: `BBacnetFileExportManager`, `BBacnetFileDescriptor`, `BBacnetFile` | Rust file descriptor/store and C File APDU/RPC modules | **Partially wired.** Separate File descriptor table and ReadFile/WriteFile transfer path are present in this PR. Close stream/record access interoperability, offset/EOF/record semantics, access policy, file metadata consistency and independent client tests. |
| Calendar: `BBacnetCalendar`, `BCalendarCreator`, `BCalendarDeletor`, Calendar descriptors | Rust calendar resource model and ReadProperty projection; C APDU codec | **Partially wired.** Validate date/date-range/weekday/exception CHOICE encodings and full object create/delete lifecycle. |
| Schedule Export / Import: `BBacnetScheduleExportManager`, `BBacnetScheduleImportManager`, `BBacnetScheduleDescriptor`, `BBacnetSchedule` | Rust schedule program/resource model; C property services | **Partially wired.** Dedicated resource contracts and schedule property projection exist. Complete schedule write/import/export commands, priority-for-writing, effective-period/exception behavior, dynamic schedule object lifecycle and wire interoperability. |
| History Import / Niagara Log Export: `BBacnetHistoryImportManager`, `BBacnetNiagaraLogExportManager`, Trend Log descriptors | Rust history bindings/records and C ReadRange/Trend Log APDU | **Partially wired.** Distinct history and TrendLog/TrendLogMultiple resource models exist; complete import/export manager flows, record encoding, timestamps, buffer properties, stop-when-full and remote history behavior remain open. |
| Trend Log Multiple: `BBacnetTrendLogMultiple`, `BTrendMultipleView` | Rust history resource model; C service codec | **Partially wired.** Keep single-value Trend Log and multi-value records distinct; prove property and record-level interoperability. |
| Alarm/event: `BBacnetAlarmDeviceExt`, `BBacnetEventProcessor`, `BBacnetNotificationClass`, `BBacnetEventEnrollment`, `BEventHandler` | Rust alarm/event model, recipient and notification policy; C event APDU encoding | **Not closed.** Registry contracts are not complete event services. Need event algorithms/status transitions, notification-class recipient lists, confirmed/unconfirmed event notifications, ACK/alarm summary/event information, event enrollment lifecycle and audit. |
| Virtual BACnet gateway/objects: `BBacnetVirtualGateway`, `BBacnetVirtualObject`, `BBacnetVirtualProperty`, `BVirtualPropertyWrite` | Rust virtual object/property model and write authority | **Not closed.** Must implement gateway mapping, virtual property projection, inbound writes and generation-safe binding as a separate path from ordinary Station point export. |
| Device/service/APDU overrides: `BApduSizeOverride`, `BServicesSupportedOverride`, `BRpmOverride`, `BSegmentationOverride`, `BServiceOverride` | Rust device capability/override policy | **Not closed.** Define override precedence and effective capability calculation. Never advertise a service or segmentation mode the worker cannot actually execute. |
| Protocol datatypes/enums: `BBacnetAny`, `BBacnetArray`, `BacnetPropertyValue`, `BErrorType`, object/property/error enums, access/security/lighting enums | Rust typed BACnet domain model and C application-data codec | **Partially wired.** Current value model covers core scalar/selected compound values; complete BACnet application-data choices, constructed values, enumerations, error/reject/abort reason preservation and round-trip fixtures remain open. |
| Polling and worker pool: `BBacnetPoll`, `BBacnetMultiPoll`, `BBacnetPollOrder`, `BBacnetWorkerPool`, `BacnetTuningPolicy` | Rust Station scheduler and C protocol worker | **Partially wired.** Keep fast/normal/slow and forced-read scheduling distinct; implement device-grouped RPM sizing, poll fairness, worker limits and per-device capability-aware fallback. |
| Diagnostics/metrics/wiretap: bytes, messages, latency, MS/TP tokens, forwarding wiretap | Rust observability model; C transport counters | **Not closed.** Metrics and tap classes in Niagara are operational behavior. Add counters, latency, protocol errors, queue pressure and MS/TP token visibility; do not treat generic process telemetry as BACnet parity. |
| Workbench / UX surfaces: `bacnet-wb`, `bacnet-ux`, manager dialogs, editors, row commands | HTML5/JavaScript engineering UI, Rust APIs | **Separate product surface.** Preserve Niagara's distinct manager attachment points and Write permissions. Point Manager's 18 columns, dialogs, import/add flows and actions require field-by-field UI parity; no protocol runtime class proves UI completion. |
| OWS / AWS modules | Explicit separate feature families | **Separate product surface.** Inventory and implement independently; do not silently merge their types or manager commands into core BACnet. |

## Global invariants required across all BACnet subsystems

1. **One authority boundary:** Rust owns Station identity, object/property model, commands, priority arbitration, authorization, audit, schedules, history, alarms, subscriptions, routing configuration and durable lifecycle. C BACnet Worker decodes/encodes/transports protocol messages; it is not the engineering authority.
2. **Identity is composite:** device/network identity plus BACnet object type/instance, property identifier and optional array index. Object identifier alone is not a proxy-point key.
3. **Capability-driven behavior:** RPM, segmentation, APDU size, supported services, COV, confirmed COV and array access must be negotiated/overridden explicitly. Do not infer support from object type or configuration defaults.
4. **Errors are data:** preserve BACnet Error, Reject, Abort and per-property/per-RPM-item failures. Partial success must not erase successful siblings.
5. **No false advertisement:** Device Object properties, Object_List, Property_List, Services_Supported, segmentation and COV capability must describe executable behavior only.
6. **Transactional engineering:** object create/delete, folder moves, writes, schedule/history changes and file operations must be validated and committed atomically in Rust, with generation fencing and audit where applicable.
7. **COV correctness:** subscription identity distinguishes object-level and property-level; recipient identity is explicit; bounded queues/coalescing are permitted only without losing required latest-value semantics; delivery baseline advances only on transport success/ACK; leases and pending work survive Station restart.
8. **Independent acceptance:** unit tests and worker sanitizer tests are necessary but insufficient. Every advertised service family needs an independent BACnet client/server round trip on Linux and Windows.
9. **Manager parity is not runtime parity:** Device, Point, Config, Schedule Import/Export, History Import, File Export, Niagara Log Export, BDT and FDT managers retain separate entry points, permissions, actions and UI bindings.
10. **No Python in the product or its validation path.** BACnet implementation remains C protocol Worker + Rust control/engineering plane; HTML5/JavaScript is the engineering UI.

## Consolidated closure order

1. Restore clean Rust formatting and green Linux/Windows Rust Supervisor CI.
2. Complete worker-initiated COV delivery RPC and confirmed/unconfirmed send/ACK/retry lifecycle; persist subscriptions/queue/lease recovery.
3. Close BACnet core property/service semantics: Property_List, Object_List, standard Device/point properties, RPM partial errors, WriteProperty/Multiple error mapping and full application-data codecs.
4. Close BACnet network topology: local ports, router discovery/routing, DNET pending traffic, BBMD/BDT/FDT and lifecycle.
5. Close File, Calendar, Schedule, Trend Log/ReadRange, Notification Class/Event Enrollment and Virtual Object wire services.
6. Close Device/Point/Config and specialized manager commands, permissions, import/add/delete workflows and Niagara Point Manager 18-column UI parity.
7. Close overrides, worker-pool/poll ordering and operational BACnet metrics/wiretap.
8. Run independent protocol interoperability suites on Linux and Windows, then update parity status only from passing evidence.

## Follow-up implementation — Property_List and RPM contract

PR #278 follow-up commits `ce247187`, `8d7a2547`, `2bcb6e8f`, `ff03b18d` and `3f0c3bb8` tighten the Rust ReadProperty projection:

- `Property_List` now lists optional properties exposed by the descriptor instead of repeating mandatory `Object_Identifier`, `Object_Name`, `Object_Type` and required object fields.
- Device Object's current model advertises an empty optional Property_List; its identity, Object_List and protocol capability fields remain readable as required properties.
- Point exports advertise Description only when present; priority array and relinquish default remain directly readable but are not duplicated as optional properties.
- File objects advertise only optional fields; File_Type, File_Size, Modification_Date, Archive, Read_Only and File_Access_Method remain readable as required File properties.
- Calendar and Schedule exports advertise optional Description rather than repeating required operational properties.
- Trend Log exports advertise only optional Description and the currently modelled Log_Interval; required counters, Enable, Stop_When_Full, Buffer_Size, Log_Buffer and Event_State remain outside Property_List.
- Generic auxiliary descriptors permit indexed Property_List reads, including BACnet array index zero (array length) and one-based element access.
- RPM's ALL/REQUIRED/OPTIONAL expansion continues to build required-first results and append only properties from the object's optional Property_List; per-property errors remain explicit.

Regression coverage was updated/added for point and Device Property_List, File array semantics, Schedule, Calendar and Trend Log Property_List, and RPM selectors. These source edits have been committed, but this note does **not** claim tests passed: the GitHub workflow query for the latest head had not yet returned a run, and the repository was not compiled locally in this session.

## Evidence references

- `BACnet-Server.md` — server/export model and manager attachment points.
- `BACnet-Network-Point-Discovery-COV.md` — network routing, discovery, proxy identity, polling and COV semantics.
- `BACnet-Schedule-History-Export.md` — schedule/history resource model and protocol boundary.
- `bacnet-file-handler-parity.md` — Niagara File object and handler behavior.
- `BACnet_extraction_report.md` and `module_inventory.csv` — ZIP inventory and class/type evidence.

This matrix is a review baseline, not a completion certificate. Any row can be promoted only after its runtime path, negative/error cases, lifecycle and independent interoperability evidence are verified.
