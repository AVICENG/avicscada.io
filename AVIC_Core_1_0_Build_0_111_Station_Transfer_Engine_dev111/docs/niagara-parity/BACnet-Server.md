# BACnet Server — Niagara 4.7 extraction and AVIC port plan

## Source boundary

Source archive: supplied Niagara 4.7 module ZIP, module version 4.7.110.26 for
`bacnet-rt` and 4.7.110.26/4.7.110.32 for the related Workbench/UX modules
as recorded in the archive inventory.

The extraction inventory identifies the following runtime types:

| Niagara type | Runtime role indicated by type/package |
|---|---|
| `BBacnetServerLayer` | BACnet server protocol layer |
| `BBacnetExportFolder` | Station-side export container |
| `BBacnetExportTable` | Export object registry/table |
| `BIBacnetExportFolder` | Export-folder contract |
| `BObjectHandler` | Server-side BACnet object/property handling |
| `BBacnetObjectCreator` / `BBacnetObjectDeletor` | Dynamic object lifecycle |
| `BNotificationClassCreator` / `BNotificationClassDeletor` | Notification-class lifecycle |
| `BEventEnrollmentCreator` / `BEventEnrollmentDeletor` | Event-enrollment lifecycle |
| `BTrendLogCreator` / `BTrendLogDeletor` | Trend-log object lifecycle |
| `BBacnetCovWorker` | COV worker support |
| `BWritableSlotsEditor` | Workbench editor for writable exported slots |
| `BBacnetExportManager` | Workbench export manager |

Related BACnet configuration object types in the same archive include
Analog/Binary/Multi-state Input, Output and Value, Device, Calendar,
Notification Class, Event Enrollment, Schedule, Trend Log and Trend Log Multiple.

The same archive inventory also exposes the export descriptor family:
`BIBacnetExportObject`, `BIBacnetCovSource`, Analog/Binary/Multi-state
read-only and writable point descriptors, `BacnetScheduleDescriptor`,
Integer/Positive Integer/Character String value descriptors, and the
server-side creator/deletor classes for Calendar, Schedule, Trend Log,
Notification Class and Event Enrollment. Workbench has three separate export
manager surfaces: `BBacnetExportManager`, `BBacnetFileExportManager` and
`BBacnetNiagaraLogExportManager`, plus `BWritableSlotsEditor`.

**Evidence qualification:** the supplied archive inventory establishes the
module/type/class names and package boundaries. A class name alone does not
prove the full bytecode algorithm or every property default. Exact behavior
must be confirmed from the archived class metadata/bytecode and Niagara
runtime observations before claiming parity. AVIC implements native contracts,
not copied Java.

## Workbench manager attachment extracted from bacnet-wb.xml

The Niagara 4.7.110.26 Workbench descriptor records these manager attachment
points and requires Write permission for each manager action:

| Workbench manager | Niagara attachment point |
|---|---|
| `BBacnetDeviceManager` | `BacnetNetwork`, `BacnetDeviceFolder` |
| `BBacnetPointManager` | `BacnetPointDeviceExt`, `BacnetPointFolder` |
| `BBacnetConfigManager` | `BacnetConfigDeviceExt`, `BacnetConfigFolder` |
| `BBacnetScheduleImportManager` | `BacnetScheduleDeviceExt` |
| `BBacnetScheduleExportManager` | `BacnetScheduleDeviceExt` |
| `BBacnetHistoryImportManager` | `BacnetHistoryDeviceExt` |
| `BBdtManager` | `BroadcastDistributionTable` |
| `BFdtManager` | `ForeignDeviceTable` |
| `BBacnetNiagaraLogExportManager` | `BacnetExportTable`, `BacnetExportFolder` |
| `BBacnetFileExportManager` | `BacnetExportTable`, `BacnetExportFolder` |
| `BBacnetExportManager` | `BacnetExportTable`, `BacnetExportFolder` |

This separates Workbench manager placement from runtime server objects. The
server's `BBacnetServerLayer` is a runtime network/protocol layer, not a
Workbench manager entry in the bacnet-wb descriptor.

The bacnet-rt type inventory additionally names the server-side object family:
`BacnetDeviceObject`, `BacnetSchedule`, `BacnetTrendLog`,
`BacnetTrendLogMultiple`, `BacnetNotificationClass`,
`BacnetEventEnrollment`, `BacnetPointDescriptor`,
`BacnetAnalogPointDescriptor`, `BacnetAnalogWritableDescriptor`,
`BacnetBinaryPointDescriptor`, `BacnetBinaryWritableDescriptor`,
`BacnetMultiStatePointDescriptor`, `BacnetMultiStateWritableDescriptor`,
`BacnetScheduleDescriptor`, `BacnetEventEnrollmentDescriptor`,
`BacnetCovWorker`, `BacnetVirtualObject` and
`LocalBacnetVirtualObject`.

## Niagara-to-AVIC responsibility map

| Niagara surface | AVIC owner | Port status |
|---|---|---|
| Server Layer / BACnet network | Rust lifecycle and C protocol worker | C BACnet/IP listener and Who-Is/I-Am handlers are wired; Worker startup is verified under Rust Supervisor on Linux and Windows |
| Export Folder / Export Table | Rust Station engineering model | Versioned object registries and validated folder hierarchy implemented in `bacnet_server_contract.rs` |
| Object Handler | C APDU decode + Rust property/command authority | ReadProperty, ReadPropertyMultiple and single WriteProperty are connected to the Rust server RPC path. WriteProperty submits asynchronously to Host Owner and ACK follows downstream ACK/readback plus durable Station projection/audit commit. WritePropertyMultiple reaches Rust but is rejected before side effects until an atomic multi-point Host command exists. Independent client acceptance remains pending |
| Object Creator / Deletor | Rust engineering commands and durable Station transaction | Point-object registry and auxiliary-object registry contracts implemented; commands not wired |
| Writable Slots Editor | Rust export-object configuration and manager UI | Priority arbitration core implemented; UI not wired |
| COV Worker | C transport delivery, Rust value revision/subscription authority | Rust subscription model, change evaluator and bounded per-recipient coalescing queue exist; Station lifecycle, APDU registration and network delivery remain open |
| Notification Class / Event Enrollment | Rust alarm/event model; C BACnet encoding | Stable component-bound registry contracts implemented; property services and lifecycle commands not wired |
| Trend Log Creator / Deletor | Rust history model; C protocol encoding | Trend Log / Trend Log Multiple registry contracts and ReadRange service path are present; complete record/property interoperability remains pending |

## AVIC Rust model now present

The initial transfer in `rust/avic-engineering-core/src/bacnet_server_contract.rs`
provides:

- BACnet object identity with object-instance range validation.
- Analog, Binary and Multi-state Input/Output/Value object families, plus Character String Value (40), Integer Value (45) and Positive Integer Value (48) descriptors extracted from the Niagara export type inventory.\n- Typed `Text`, `Signed` and `Unsigned` value support for those added descriptor families; their write operations use the same Rust-owned priority arbitration.
- Stable Station point binding (Station ID, point ID and generation).\n- Separate descriptor slot name convention (`analogValue_1`, `trendLog_0`, `schedule_2`) from the BACnet Object_Name exposed on the wire.
- Export table uniqueness for Object Identifier and Object Name.
- BACnet Device Object metadata and deterministic Object_List generation (Device Object first, then point, auxiliary and dedicated File descriptors in numeric type/instance order).\n- Niagara Export Folder hierarchy and folder references for both point and auxiliary descriptors, including atomic folder creation and safe deletion rules.\n- A dedicated `BacnetServerFileDescriptorTable` for Niagara `BBacnetFileDescriptor`, separate from point, schedule, history and alarm/event descriptors. It binds a BACnet File object (type 10) to a Station file ID and generation, and records Stream/Record access mode, read-only policy, file size and content revision. File payload ReadFile/WriteFile services are not implemented.\n- Distinct Niagara export manager surfaces are documented; the File Export Manager now has its own Rust descriptor table. Manager UI and file/history transport handlers remain unimplemented.
- Manager operation contracts now distinguish point/object, folder, schedule, file and history export create/delete actions. They remain Rust engineering command contracts and deliberately map to no C Worker IPC command until an authorized Station command path and protocol handler exist.
- File descriptors are validated in their own versioned table; Object_List and cross-table uniqueness include BACnet File objects, and Export Folder deletion is blocked while a file descriptor references it.
- Added Character String Value (40), Integer Value (45) and Positive Integer Value (48) object families with typed String/Signed/Unsigned Present_Value and commandable priority arbitration.
- Descriptor slot names follow Niagara's `<objectType>_<instance>` convention and remain separate from BACnet Object_Name.
- A separate auxiliary-object registry for Calendar, Schedule, Trend Log, Trend Log Multiple, Notification Class and Event Enrollment, each with a stable Station component binding and generation.
- Auxiliary-object create, lookup, mutable lookup and delete operations keyed by numeric BACnet Object Identifier.
- A separately versioned auxiliary registry schema; unknown versions fail validation instead of being silently accepted.
- Niagara Export Folder hierarchy with stable folder IDs, parent-child validation, duplicate sibling-name rejection, cycle detection and safe deletion.
- Point and auxiliary export descriptors can reference folders; a folder cannot be removed while it contains descriptors or child folders.
- BACnet File object (type 10) is represented in the auxiliary export-object family; file payload transport remains unimplemented.
- Folder insertion is atomic: a missing parent or invalid hierarchy does not leave a partially inserted folder.
- Cross-table Object Identifier and Object Name uniqueness, including collision checks against the Device Object.
- Backward-compatible deserialization of earlier Device Object records without the auxiliary-object table.
- Datatype validation for Real, Boolean and Unsigned present values.
- Commandability limited to Output and Value object types.
- A 16-entry Priority_Array, with BACnet's 1-based priorities represented
  internally as a zero-based fixed array.
- Highest active priority wins (lowest priority number); Null relinquishes the
  selected slot; Relinquish_Default is used when all slots are Null.
- Value revision changes only when the effective Present_Value changes, with
  overflow rejected rather than silently wrapping.

The module contains unit tests for the above behaviors. These tests are not
evidence of BACnet wire interoperability.

### Additional Niagara value descriptor mapping

| Niagara export descriptor family | BACnet object type | AVIC value representation |
|---|---:|---|
| Analog Input / Output / Value | 0 / 1 / 2 | Real |
| Binary Input / Output / Value | 3 / 4 / 5 | Boolean |
| Multi-state Input / Output / Value | 13 / 14 / 19 | Unsigned |
| Character String Value | 40 | Text |
| Integer Value | 45 | Signed |
| Positive Integer Value | 48 | Unsigned |

These IDs are protocol object-type identifiers, not Niagara tree slot IDs.
Niagara's tree descriptor slot name is generated separately using the
`<objectType>_<instance>` convention. The BACnet `Object_Name` is another
independent property and must not be derived by overwriting the descriptor
slot name.



## Server-side wire value codec — current transfer

The server APDU value codec is isolated in
`native-workers/bacnet-c-worker/src/bacnet_server_value_codec.c`. It consumes
the Rust `BacnetReadPropertyValue` tagged representation and encodes the
BACnet application or constructed value form required by each type:

- Scalar Null, Boolean, Unsigned, Signed, Real, CharacterString, Enumerated,
  BitString and ObjectIdentifier values, plus nested arrays.
- DateTime as BACnet Date + Time, and CalendarEntry's Date, DateRange and
  WeekNDay choices.
- Schedule Date Range, Schedule Value and Schedule Time Value.
- Weekly Schedule as seven daily schedules, including empty days.
- Schedule Exception as one or more BACnet Special Event records, and local
  Device Object Property References for scheduled targets.

The dedicated C test target round-trips constructed values through the pinned
BACnet Stack decoders. This is codec evidence; it does not replace the live
ReadProperty/RPM client interoperability test above.

## Required protocol implementation sequence

1. **Server lifecycle and network binding**
   - Server instance configuration, Device Object identity, vendor/model data,
     network/port lifecycle and clean shutdown.
   - Server bind must use the existing BACnet Network port/worker supervision;
     it must not create a second Station driver or bypass worker lease/fencing.
2. **Object database and required read services**
   - Device Object and Object_List publication.
   - ReadProperty and ReadPropertyMultiple with correct array-index behavior,
     property-not-supported and unknown-object errors.
   - Property metadata: datatype, mutability, array-ness, optionality and
     object-type-specific support.
3. **WriteProperty**
   - Decode and validate the complete request before mutation.
   - Enforce object/property mutability, datatype, array index and priority.
   - Commandable Present_Value uses Priority_Array arbitration and
     Relinquish_Default; Null relinquishes only the addressed priority.
   - Non-commandable Input objects reject writes.
   - Route accepted writes through Rust authorization, OWN/Authority/Lease,
     Station command validation and audit. C must not write Station storage.
   - Return protocol ACK/Error/Reject/Abort according to the actual failure.
4. **COV**
   - SubscribeCOV and SubscribeCOVProperty, confirmed/unconfirmed delivery,
     lifetime expiry, cancellation, process restart behavior and subscription
     limits.
   - Publish only effective value/property changes; use monotonic revisions
     to suppress duplicates and stale generations.
5. **Dynamic object management**
   - Create/Delete Object, instance allocation, name/ID uniqueness, object
     type capabilities and transactional persistence.
   - Niagara-specific Calendar, Schedule, Notification Class, Event Enrollment
     and Trend Log creators/deletors are separate object families, not generic
     point aliases.
6. **Events and history**
   - Notification Class recipient/process configuration, Event Enrollment,
     EventNotification state transitions and alarm correlation.
   - Trend Log / Trend Log Multiple data-source mapping and record semantics.
7. **Workbench/HTML managers**
   - BACnet Export Manager, BACnet File Export Manager and BACnet Niagara Log Export Manager attached at the Niagara-equivalent Export Table/Export Folder.\n   - Keep component export descriptors, file descriptors and history/log descriptors as distinct categories; do not collapse them into one generic point type.
   - Export table rows, Writable Slots editor, object lifecycle actions,
     validation errors, permissions and audit history.
   - No UI action is enabled until its Rust command and C protocol path exist.

## Interoperability acceptance

- BACnet/IP server is discoverable by an independent client (Who-Is/I-Am).
- Device Object and Object_List can be read; every advertised object can be read.
- ReadPropertyMultiple works with mixed supported/unsupported properties.
- WriteProperty checks object type, property, datatype, array index and priority.
- Priority 8 write is overridden by priority 4; relinquishing priority 4 restores
  priority 8; relinquishing the final active slot restores Relinquish_Default.
- Input object writes are rejected and do not mutate Station points.
- Unauthorized writes are rejected without changing the export table or Station.
- COV subscriptions deliver effective changes, respect lifetime and do not
  publish stale point generations.
- Create/Delete Object and restart persistence are tested.
- Linux and Windows CI, strict C warnings, Rust fmt/test/clippy, simulator tests
  and at least one independent BACnet client interoperability test pass.

## Current status

The BACnet Server is now beyond the initial model-only slice. The C Worker
registers server-side Who-Is/I-Am, ReadProperty, ReadPropertyMultiple,
WriteProperty, WritePropertyMultiple, ReadRange and File service handlers.
Confirmed property/write requests cross the C-to-Rust RPC boundary; Rust owns
the object model, property validation, priority arbitration and write outcome.
The C server value codec covers scalar values, arrays, DateTime, CalendarEntry,
Schedule Date Range, Schedule Value, Schedule Time Value, seven-day Weekly
Schedule, Schedule Exception and Schedule Object Property Reference values.

Verified in the current BACnet CI run: Linux and Windows C Worker builds,
C codec tests, Rust Supervisor startup tests, Linux BACnet simulator discovery
and TrendLog ReadRange tests, and BACnet value/RPM fuzz targets. This verifies
the worker, codec and existing discovery/history paths; it is not yet proof
that an independent BACnet client can read and write AVIC-exported server
objects end to end.

Full BACnet Server readiness must remain below complete until an independent
BACnet client test exercises Device Object/Object_List, ReadProperty,
ReadPropertyMultiple, WriteProperty, WritePropertyMultiple, priority
relinquish, structured Schedule/Calendar values and error responses through
the live Rust Supervisor + C Worker path. COV notifications, dynamic object
lifecycle and the remaining Niagara server services also remain outstanding.


## COV subscription lifecycle — direct Niagara bytecode comparison

This section is based on the extracted Niagara 4.7 classes `CovHandler`, `BBacnetCovWorker`, `BBacnetCovWorker$WorkerThread`, `BBacnetCovSubscription` and the confirmed/unconfirmed COV notification request classes, not on class-name inference alone.

### SubscribeCOV (service choice 5)

- Niagara resolves the monitored Object_Identifier through the local BACnet export registry. Missing object returns Error OBJECT/31; an export whose backing object is absent returns DEVICE/1000; an object not implementing `BIBacnetCovSource` returns PROPERTY/45.
- Lifetime above signed 32-bit maximum returns SERVICES/37. Zero is accepted as an infinite lifetime for a live subscription; a cancellation request removes a matching address + subscriber process + object subscription if present and still returns SimpleACK when it is absent.
- Subscription identity uses the BACnet source address, Subscriber_Process_Identifier and monitored object. A renewal changes `issueConfirmedNotifications`, restarts the source timer and retains the subscription; a new subscription captures the current output value, starts its timer and registers with the COV source.
- Niagara does not use the remote Device Object instance as the subscription key.

### SubscribeCOVProperty (service choice 28)

- Niagara first resolves the exported object and checks that the requested property is in that object's Property_List. Missing object returns OBJECT/31; missing backing object returns DEVICE/1000; a property not in Property_List returns PROPERTY/32.
- Object_Name (77), Object_Identifier (75), Object_Type (79), Description (28) and Property_List (371) are explicitly rejected with PROPERTY/44.
- A valid property must still belong to an export implementing `BIBacnetCovSource`; otherwise Niagara returns PROPERTY/44.
- Subscription identity includes source address, process ID, object, property ID and property array index. A new property subscription captures its current property value, starts its timer and registers it. Renewal updates confirmed-notification mode and restarts the timer; cancellation removes the matching record and returns SimpleACK even if it is already absent.

### COV delivery worker

- Niagara separates request handling/subscription ownership from outbound delivery. `BBacnetCovWorker` keeps independent queues per recipient address and runs a configurable worker pool.
- The extracted defaults are `maxQueueSize=1000` and `numberOfThreads=2`. When a recipient queue is full, Niagara looks for an existing `ICoalesceable` item and coalesces the new value into that pending notification; if no matching item can be coalesced, the queue-full condition is reported.
- Stale recipient queues are cleaned periodically (one-hour schedule) and can also be removed through the manager action. The worker starts/stops its thread pool with the component lifecycle.
- Confirmed and unconfirmed notifications use distinct BACnet service choices. Confirmed delivery must be correlated with the notification acknowledgement; the subscription handler itself only returns the Subscribe SimpleACK.

### AVIC implementation and remaining boundary

- `bacnet_server_cov.rs` now models source endpoint + process ID + object + property identity, finite lifetime, renewal revision, cancellation, expiry and Station-generation fencing. The source endpoint is validated as an IP address and nonzero UDP port.
- `bacnet_server_cov_publish.rs` evaluates committed value snapshots and COV Increment against the last successfully delivered value. It does not advance the delivery baseline when merely creating a candidate.
- A Niagara-shaped bounded queue now partitions by recipient endpoint, defaults to 1000 pending items, coalesces only a pending item for the same subscription, rejects stale revisions, and fences queued work by Station generation. Regression tests cover capacity, endpoint isolation, coalescing and generation cleanup.
- StationRuntime owns the subscription table, publisher baselines and bounded recipient queue. Its APIs create/renew/cancel subscriptions, expire finite lifetimes, queue committed source snapshots, dequeue live generation/revision-matched candidates and advance delivery baselines only after a transport-success/confirmed-ACK callback. Stop, fault and Generation replacement clear all COV state.
- The C Worker registers confirmed SubscribeCOV (5) and SubscribeCOVProperty (28) handlers. The main process loop now multiplexes Supervisor IPC readiness with an idle BACnet/IP receive tick: while the Worker is running and no synchronous command owns the receive loop, it polls `datalink_receive()` and advances TSM/datalink maintenance timers instead of blocking indefinitely on `read_frame()`. This closes the previously identified idle receive starvation at the implementation level. It is not yet an interoperability claim: the updated loop still requires Linux/Windows CI and an independent BACnet/IP client round trip, including confirmed service ACK behavior.
- The current Rust dispatcher checks that the monitored object exists in the point export table. It does **not yet** reproduce Niagara's complete Property_List membership check, the explicit non-COV property rejection list, or the backing-object / BIBacnetCovSource capability distinction. Those are open parity gaps; the Niagara error-code mapping must be added before claiming semantic equivalence.
- Still missing: a C↔Rust delivery pull/ack contract, delivery integration with committed Station point changes, outbound Confirmed/Unconfirmed COV Notification APDUs, invoke-ID correlation, SimpleACK/Error/Reject/Abort handling for confirmed notifications, retry/timeout policy, durable in-flight recovery, and independent-client round-trip tests. The present COV queue and publisher state are in-memory StationRuntime state and are cleared on Station generation/lifecycle transitions; they are not a durable notification WAL.
- Therefore incoming SubscribeCOV dispatch is connected but not interoperability-verified; outbound COV delivery is not implemented. AVIC server-side COV is not yet a network-complete Niagara replacement.

## Notification Class and Event Enrollment — Niagara descriptor transfer

The Niagara archive inventory contains separate `BBacnetNotificationClassDescriptor` and `BBacnetEventEnrollmentDescriptor` families, with independent `BNotificationClassCreator/Deletor` and `BEventEnrollmentCreator/Deletor` lifecycle components. AVIC transfers these as distinct Rust engineering resources in `bacnet_server_events.rs`; they are not generic point descriptors and are not collapsed into COV subscriptions.

- Notification Class retains the three transition priorities, acknowledgement-required transition mask, recipient Device/process identities, valid-day mask, daily time window, transition filter and confirmed-notification preference.
- Event Enrollment retains monitored object/property reference, event type, typed event parameters, Notification Class reference, notify type and event-enable mask.
- Typed validation rejects invalid object-type IDs, malformed transition masks, duplicate recipients, invalid time windows, mismatched event-parameter variants and missing Notification Class references.
- Notification Class deletion is guarded while Event Enrollment descriptors still refer to it.
- Both tables are versioned, independently serializable and have stable Niagara-style descriptor slot names.
- These are engineering descriptor/lifecycle contracts only. Event state evaluation, EventNotification APDUs, acknowledgement processing, recipient scheduling and actual network delivery remain unimplemented.

The ZIP extraction inventory establishes the class families and creator/deletor split; where the archive inventory does not expose a concrete algorithm, AVIC does not claim exact Niagara implementation equivalence.


### Device Object integration for Notification Class / Event Enrollment

The typed Notification Class and Event Enrollment tables are now owned by `BacnetServerDevice`, not left as detached registries. Device validation checks their internal schema and references, validates Export Folder membership, and enforces Object_Name/Object_Identifier uniqueness across point exports, auxiliary objects, files, Notification Classes and Event Enrollment objects. Both object families are included in the synthesized Device Object `Object_List` and sorted with the other exported object identifiers. The Device Object itself remains first.

The manager catalog now exposes distinct create and delete operations for Calendar, Notification Class, Event Enrollment and Trend Log resources, matching the ZIP's separate creator/deletor component inventory. These remain Rust engineering operations; none is mapped to a direct C Worker command. Notification Class deletion is guarded while Event Enrollment descriptors still reference it.

Current boundary: the descriptors and lifecycle contracts do not yet implement BACnet CreateObject/DeleteObject APDUs, EventNotification services, event-state algorithms, acknowledgement tracking, recipient time-window dispatch or a manager UI.


## Calendar descriptor transfer (Niagara 4.7)

The Niagara BACnet ZIP inventory identifies a dedicated `BacnetCalendarDescriptor`, `CalendarCreator`, and `CalendarDeletor`; Calendar is modeled as its own BACnet object family (object type 6), not as a generic Schedule or auxiliary-object row. AVIC adds `bacnet_server_calendar.rs` with typed BACnet `CalendarEntry` choices (`date`, `dateRange`, `weekNDay`), wildcard date octets, leap-year/date validation, duplicate-entry checks, inclusive date-range matching, and calendar membership evaluation. The versioned Calendar table is owned by `BacnetServerDevice`, validates folder membership and cross-family Object_Name/Object_Identifier uniqueness, and contributes Calendar object IDs to Device `Object_List`. Calendar removal is a distinct Rust lifecycle operation. This is the AVIC-native descriptor and date-list contract; BACnet ReadProperty/APDU dispatch, calendar service encoding and independent-client interoperability are not implemented by this change.


## Schedule program and Calendar exception resolution (Niagara 4.7)

The Niagara archive inventory identifies `BacnetScheduleDescriptor`, `BacnetDynamicScheduleDescriptor`, `ScheduleCreator` and `ScheduleDeletor` as distinct server export/manager surfaces. The inventory establishes these type families and lifecycle boundaries; it does not expose complete slot metadata or prove separate Niagara Boolean/Numeric/Enum/String descriptor classes. AVIC therefore uses a single typed Schedule program with explicit value-kind variants rather than inventing unsupported Niagara class names.

AVIC adds a typed weekly program (seven daily time/value lists), effective period, default value, write priority, target Object-Property references, exception SpecialEvents and Calendar references. Schedule exception periods reuse the same BACnet `CalendarEntry` CHOICE implementation as the Calendar object: date, dateRange and weekNDay, including BACnet wildcard semantics. Calendar-reference exceptions resolve by Calendar object instance against the caller's immutable Calendar table.

The pure Rust `evaluate_at` function resolves the local Station date/time supplied by its caller, chooses the matching exception with the lowest numeric event priority, otherwise uses the weekday program, then selects the latest time/value entry not later than the requested minute. Before the first daily entry, and outside the effective period, it returns Schedule_Default. The Station clock service must perform timezone/DST conversion before evaluation; this module deliberately does not guess timezone policy. Validation covers type consistency, finite Real values, date range, time ordering, event priorities, target-reference uniqueness and missing Calendar references.

This completes configuration and deterministic evaluation semantics only. Applying the resulting value to Station points still requires the Rust command/priority/authority path; APDU ReadProperty/WriteProperty/CreateObject services, C Worker encoding/network transport, schedule persistence/runtime orchestration and independent BACnet-client interoperability remain outstanding.


### Device Object integration for typed Schedule and Niagara Log Export

Typed Schedule exports (BACnet object type 17) and History/Trend Log exports (TrendLog type 20, TrendLogMultiple type 27) are now first-class tables owned by `BacnetServerDevice`, rather than detached manager-side registries. Device validation validates both tables, checks each descriptor's Export Folder membership, and enforces Object_Name/Object_Identifier uniqueness against points, auxiliary objects, files, Calendar, Notification Class and Event Enrollment. Both descriptor families contribute numeric-sorted IDs to Device `Object_List`; dedicated Rust removal methods preserve their distinct lifecycle operations. Export Folder deletion is blocked while either family still references that folder. New serde-defaulted Device fields retain compatibility with existing station JSON.

This integration publishes descriptor identities only. It does not claim the server currently answers ReadProperty/ReadPropertyMultiple for Schedule/TrendLog, nor that history records are read from Station storage over BACnet. Schedule execution still needs to submit values through Rust Station command authority/priority/audit; TrendLog services still need a Rust history read/append bridge and C Worker APDU encoding.


## TrendLog / TrendLogMultiple runtime buffer (Niagara Log Export)

Niagara archive evidence identifies the BACnet runtime history/trend-log family, the Niagara Log Export manager, history import manager and TrendLogMultiple view. AVIC keeps Log Export descriptors separate from File Export and Schedule resources. The typed descriptor binds one source for TrendLog or multiple ordered sources for TrendLogMultiple, and carries enable, stop-when-full, buffer capacity and record-shape policy.

A new Rust-owned runtime buffer now stores timestamped records with sequence number, BACnet StatusFlags and typed values. It implements bounded rolling retention (evict oldest) or stop-when-full behavior, explicit enable/disable, clear, cumulative total-record count, buffer status, and bounded ReadRange windows by buffer position or sequence number. TrendLog accepts exactly one value per record; TrendLogMultiple requires one value per configured source. Timestamps, StatusFlags, finite numeric values and record shape are validated before counters or storage mutate.

The Station ingest entry point accepts ordered samples only when station ID, history ID and generation exactly match the descriptor captured at buffer creation. A stale generation or swapped source identity is rejected before append. Authorization and source retrieval remain the responsibility of the Rust Station history service; the BACnet buffer is not an alternate history authority.

Boundary: this is runtime storage and local ReadRange selection logic, not the BACnet ReadRange APDU service. ReadRange-by-time, wire encoding/decoding, APDU segmentation, network responses, restart durability/WAL integration, and a production Station-history subscription/adapter remain outstanding. C Worker is only to encode/transport Rust-authorized responses.


### TrendLog buffer correctness refinements

The buffer rejects non-increasing sequence numbers and validates inclusive time windows for local ReadRange selection. A stop-when-full transition advances the buffer revision even though the rejected sample is not counted or stored. Re-enabling a stopped/full buffer does not silently clear the stopped state; an explicit clear is required before recording can resume. This prevents a write to Enable from bypassing the configured stop-when-full policy.


### Station runtime materialization of Log Export descriptors

The runtime buffer table can now atomically materialize the complete validated Niagara Log Export descriptor table. It retains existing runtime state and stages all new buffers in a temporary table; any duplicate object family/instance or invalid descriptor aborts without partially changing the live table. Removal is keyed by BACnet object family plus instance so TrendLog and TrendLogMultiple with the same instance number remain distinct. This is the descriptor-to-runtime construction boundary; it does not yet subscribe to the Station History service automatically.


### Niagara Log Export manager lifecycle correction

The Log Export manager operation catalog now exposes both Create and Delete for TrendLog exports, alongside the existing Create/Delete History Export operations. The parity test asserts both lifecycle commands are attached to the Niagara Log Export manager. These remain Rust engineering-manager operations and intentionally do not dispatch directly to the C protocol worker.


### Rust ReadRange request/ACK contract for TrendLog objects

A service-level Rust contract now resolves ReadRange requests by BACnet Object Type and instance for TrendLog (20) and TrendLogMultiple (27), then dispatches the selected reference form (buffer position, sequence number or timestamp window) to the runtime buffer. The ACK model returns the exact object identity, records, item count, buffer revision and the first sequence number actually present in the returned records. Empty results carry no fabricated first-sequence cursor. Unknown object families/instances and invalid ranges fail explicitly.

This is the Rust service contract immediately above the protocol boundary. It is not yet wired to the BACnet C stack's inbound ReadRange request callback or APDU encoding/segmentation; those remain the next protocol integration stage.


### ReadProperty resolution contract

The Niagara archive includes the BACnet server object-handler family (`BObjectHandler`) alongside the Device/point export descriptors and creator/deletor managers. AVIC now has a Rust-owned property resolver for the Device Object and exported point objects. It returns typed property values and echoes the exact Object_Identifier, Property_Identifier and optional Array_Index in the response contract.

Device Object properties currently resolved include Object_Identifier, Object_Name, Object_Type, Object_List, Vendor_Identifier, Vendor_Name, Model_Name, Firmware_Revision, Application_Software_Version, Protocol_Revision, Max_APDU_Length_Accepted and Segmentation_Supported. Object_List supports BACnet array semantics: index zero returns the element count and positive indices are one-based.

Exported point objects currently resolve Object_Identifier, Object_Name, Object_Type, Description, Present_Value, Out_Of_Service, Status_Flags, configured Units, Priority_Array and Relinquish_Default. Priority_Array supports whole-array, length and one-based slot reads. Properties without an authoritative value in the engineering model are reported unsupported rather than fabricated.

This is the Rust resolution layer, not an APDU server: inbound confirmed ReadProperty dispatch, BACnet Error encoding, response segmentation and the C Worker callback remain to be integrated and tested against a BACnet client.


### ReadPropertyMultiple resolution contract

The same Rust resolver now accepts BACnet ReadAccessSpecifications containing one object and multiple property references. It returns one ordered result per requested property and preserves property-level Error outcomes alongside successful siblings, as required for ReadPropertyMultiple response construction. Requests are bounded to 256 object specifications and 4,096 property results to prevent unbounded allocation. Empty specifications and empty property lists are rejected. The C Worker still needs inbound RPM callback dispatch and BACnet APDU encoding/segmentation.


The common identity projection is also available for the other object families included in Device Object.Object_List: Calendar, Schedule, TrendLog, TrendLogMultiple, File, Notification Class, Event Enrollment and the auxiliary descriptor family. For these objects the resolver currently supports Object_Identifier, Object_Name, Object_Type and Description. Resource-specific properties such as Calendar Date_List, Schedule program properties, TrendLog Log_Buffer, File services and event properties remain unsupported until their typed wire-value codecs and service handlers are added; they are not returned as placeholder values.


## ReadRange — signed range selection

The Niagara archive separates BACnet runtime history/trend-log classes from Workbench Log Export manager classes. AVIC keeps the Station history store authoritative and materializes bounded TrendLog/TrendLogMultiple runtime buffers from validated Station history bindings; the BACnet-facing buffer is not an independent history source.

The Rust local-history ReadRange projection supports BACnet ByPosition, ByTime and ReadAll. BySequence is decoded at the C boundary but rejected by the Niagara local-history descriptor with Reject reason 6. Positive and negative counts preserve forward/backward cursor direction while returned rows are emitted in ascending sequence order. ByPosition uses the history cursor's row index: positive counts start at the requested one-based row (zero aliases the first row), while negative counts return the final abs(count) supported rows and ignore the reference index. ByTime queries the history database directly, excludes rows equal to the reference timestamp, and returns the first N later or last N earlier rows in chronological order. Neither public mode is converted into a sequence-number cursor. The ACK reports the first actual returned sequence number, item count and buffer revision; an empty result has no fabricated cursor.

The buffer rejects zero counts, invalid timestamps/ranges, stale Station binding generations, non-increasing sequence numbers, invalid record shape/status flags, and non-finite numeric values. Rolling buffers evict oldest records only when configured not to stop when full; stop-when-full preserves existing records and stops logging.

**Boundary:** this is the Rust ReadRange selection/ACK data contract only. The confirmed-service APDU decoder/dispatcher, BACnet ReadRange ACK wire encoder, segmentation, and C Worker transport callback are still outstanding. C must receive only the Rust-resolved record batch and encode/send it; it does not own history, sequence allocation, or retention policy.


## WriteProperty / WritePropertyMultiple — Rust command gate

The Niagara BACnet runtime inventory includes the confirmed WriteProperty and WritePropertyMultiple service families. The BACnet Server object model also contains commandable object types and a 16-slot Priority_Array; a Null write relinquishes the selected slot, the lowest numbered active priority wins, and Relinquish_Default is used when no slot remains active.

AVIC implements the engineering-side Present_Value write path in `bacnet_server_write.rs`:
- Only Present_Value (property 85) is currently accepted; indexed writes and other properties are rejected explicitly rather than silently ignored.
- An omitted BACnet priority defaults to 16. Explicit priorities are validated by the 1..16 contract.
- Input objects remain non-commandable. Value type and finite-number checks are delegated to the canonical exported-object arbitration contract.
- A request carries principal, Station ID, expected Station generation and lease epoch. The Rust authority callback must validate RBAC, object/point scope, live Station generation and current lease epoch; request fields are fencing inputs, not an authorization grant.
- The Rust audit service receives a batch of immutable events containing principal, object/point binding, generation/lease, priority, requested and previous/effective values, and resulting value revision.
- WritePropertyMultiple validates and authorizes every entry against a cloned export table, validates the completed model, appends the audit batch, and only then swaps the export table. A failed authorization, model validation, or audit append leaves the published export table unchanged. Request order is preserved.

The batch transaction is an AVIC safety policy; it is not a claim that Niagara's internal implementation uses the same database transaction mechanism.

**Boundary:** this is not yet a network service implementation. The C Worker still needs confirmed-service APDU decode/dispatch, BACnet SimpleACK/Error encoding, segmentation/retry handling, and a narrow IPC callback carrying the decoded request to Rust. The Worker must not make authorization decisions, persist audit records, mutate Station points, or own the priority array.


## Rust confirmed-service dispatch boundary

A typed Rust service router now composes the existing Device/Object property resolver and command gate. Its decoded request envelope covers ReadProperty, ReadPropertyMultiple, WriteProperty and WritePropertyMultiple. It enforces bounded RPM object/property fan-out and bounded WPM item count before dispatch, preserves per-property RPM outcomes, and returns typed Rust ACK models for the C protocol layer to encode.

The envelope deliberately contains no principal ID, Station ID, generation, lease epoch, authorization boolean, or audit payload. Those values are supplied by the trusted Rust Runtime from the active Worker/Station session. Write dispatch still passes through the Rust authority callback and audit-before-commit transaction; C-decoded packet fields cannot manufacture command authority. Regression tests cover envelope round-trip, unknown authority fields, empty and oversized RPM/WPM requests.

### Confirmed C Worker integration gap — inspected, not assumed

The BACnet Worker is not merely an outbound client: `start_stack()` calls `avic_bacnet_server_file_service_register()`, which installs inbound confirmed handlers for ReadProperty, ReadPropertyMultiple, WriteProperty, WritePropertyMultiple, AtomicReadFile, AtomicWriteFile and ReadRange. `main.c` additionally installs outbound confirmed-ACK handlers for client ReadProperty/RPM/ReadRange transactions. SubscribeCOV, server-side COV notification transmission and EventNotification/alarm transport are not registered yet; those remain distinct server work.

The pinned upstream BACnet stack exposes server handlers, but its stock ReadProperty and WritePropertyMultiple implementations call the stack's Device_Read_Property / Device_Write_Property functions directly. AVIC must not wire those stock callbacks as-is: that would put object resolution or command mutation inside the C stack and bypass the Rust-owned Station model, authorization, priority arbitration and audit gate. The correct integration is a BACnet-only server callback/IPC adapter: decode the confirmed request in C, submit a bounded typed request to Rust with trusted session context bound outside the APDU, receive a typed result/error, then encode the corresponding BACnet ACK/Error in C. No C-side fallback may serve a local duplicate object database.

The shared Worker Data Plane v1 currently defines HELLO, READY, TELEMETRY_BATCH, ACK and NACK frame kinds; its Rust ingress hub is a bounded telemetry admission path, not a general request/response command RPC. The new service router is therefore a Rust service boundary, not a claim that the existing telemetry transport already carries BACnet server requests. A separate, explicitly versioned BACnet server IPC contract and authenticated request/response transport are still required before enabling APDU handlers.

**Current status:** Rust service dispatch boundary implemented; C inbound APDU registration and authenticated C↔Rust service IPC not implemented. BACnet server is not yet complete or interoperable. No other protocol implementation is changed by this slice.


### BACnet File ReadProperty — read-only policy projection

- Rechecked the Niagara 4.7 archive inventory: the runtime module declares BacnetFileDescriptor, ReadFileConfig and WriteFileConfig; the Workbench module declares a separate BacnetFileExportManager, with File Export ordering/name/type/size/last-modified column classes. The archive inventory establishes these distinct runtime and manager surfaces; it does not expose every slot implementation in the report.
- AVIC File Object ReadProperty now resolves the BACnet Read_Only property (99) directly from the validated Rust File descriptor, alongside File_Access_Method (41) and File_Size (42). It returns a BACnet Boolean and never infers writability from a file name or access mode.
- Regression coverage verifies a read-only exported file returns true. File descriptor validation and File transfer preparation already reject writes for read-only descriptors.
- Evidence boundary: this is descriptor-backed property projection only. The Niagara File Export Manager's exact row ordering, file type and last-modified calculations still require extraction of the corresponding Workbench class behavior. ReadFile/WriteFile APDU decode/ACK encoding, authenticated Rust IPC, Station Store commit and live BACnet interoperability remain outstanding.

## Calendar Date_List ReadProperty projection

The Niagara ZIP contains a dedicated Calendar descriptor and Calendar creator/deletor family. Direct BBacnetCalendarDescriptor bytecode confirms REQUIRED_PROPS [75,77,79,85,23] and OPTIONAL_PROPS [28]; Property_List therefore contains Present_Value (85), Date_List (23) and Description (28), omitting the three mandatory identity properties. Niagara reads Present_Value from the live Calendar output, supports Date_List replacement through WriteProperty, and implements AddListElement/RemoveListElement as distinct list-change operations. AVIC now exposes the same Property_List membership and array semantics, and preserves each Date_List CHOICE (date/dateRange/weekNDay). Present_Value is explicitly Property Not Supported until the Station clock/output snapshot is connected. The Rust Calendar table now has atomic Date_List replace/add/remove operations: Add ignores already-equivalent entries; Remove verifies every requested entry before mutating, so a missing member cannot partially remove the list; each successful mutation advances the descriptor revision. The BACnet WriteProperty/AddListElement/RemoveListElement APDU routes and Station authorization/audit transaction remain open.


### Direct Niagara Schedule/Calendar property semantics

The ZIP's BBacnetScheduleDescriptor bytecode confirms the full required/optional split. Required properties are Object_Identifier (75), Object_Name (77), Object_Type (79), Present_Value (85), Effective_Period (32), Schedule_Default (174), List_of_Object_Property_References (54), Priority_for_Writing (88), Status_Flags (111), Reliability (103) and Out_Of_Service (81). Optional properties are Description (28), Weekly_Schedule (123) and Exception_Schedule (38). Niagara's Property_List excludes the three mandatory identity properties, but RPM selectors still include them in ALL/REQUIRED. AVIC's former Schedule Property_List incorrectly included Property_List itself and omitted Present_Value/Status_Flags/Reliability/Out_Of_Service; the property list and selector expansion have now been corrected and covered with exact cardinality tests.

Niagara Schedule WriteProperty bytecode accepts Effective_Period, Weekly_Schedule, Exception_Schedule, List_of_Object_Property_References, Priority_for_Writing and Out_Of_Service; Object_Name and Description are also writable. Priority_for_Writing is constrained to 1..16. Out_Of_Service writes are rejected when the schedule output is linked. AVIC still lacks the equivalent Station-authorized schedule configuration transaction and output-link guard; these are not silently treated as supported.

The Calendar descriptor's Date_List is writable as a complete decoded CalendarSchedule, preserving the existing cleanup-expired-events policy. AddListElement decodes a sequence of CalendarEntry CHOICE values and appends them; RemoveListElement first verifies every requested entry exists (using Niagara schedule equivalence) before removing any, so the removal operation is all-or-nothing. The corresponding BACnet confirmed services and atomic Rust model/audit transactions remain to be connected. AVIC's Calendar Property_List and RPM selectors now match the extracted required/optional split; Present_Value still awaits a Station clock snapshot.

## Schedule ReadProperty projection

- Added Rust ReadProperty projections for Niagara Schedule configuration backed by the typed program: Effective_Period (32), Exception_Schedule (38), List_of_Object_Property_References (54), Priority_for_Writing (88), Weekly_Schedule (123) and Schedule_Default (174). Direct bytecode comparison also corrected the Schedule Property_List and RPM selector sets to the Niagara REQUIRED_PROPS [75,77,79,85,32,174,54,88,111,103,81] and OPTIONAL_PROPS [28,123,38].
- Weekly_Schedule is exposed as seven indexed daily arrays of typed Time_Value entries; Exception_Schedule preserves typed exception/date CHOICE data; target references retain object/property/array-index fields. Array index zero returns the count, positive indexes are one-based, and array indexes on scalar properties are rejected.
- Descriptor-only Schedule imports without an AVIC-owned program continue to expose identity properties only; no fabricated weekly/exception values or current Present_Value are returned. Present_Value requires a trusted Station-local clock and schedule execution binding and remains outstanding.
- This is a Rust property projection, not an inbound ReadProperty APDU handler or a complete BACnet application-tag encoder. C Worker dispatch, ACK/Error wire encoding, segmentation and simulator interoperability remain open.


## File Export ReadProperty projection

- Added ReadProperty support for Niagara File Export descriptors: File_Access_Method (41) and File_Size (42), alongside Object_Identifier/Name/Type/Description.
- Stream and Record map to BACnet enumerated values 0 and 1. The AVIC 64-bit stored size is range-checked before encoding as BACnet Unsigned; overflow returns an explicit value-range error rather than truncating.
- The descriptor's local read-only policy is deliberately not exposed as a fabricated BACnet property. File payload access, ReadFile/WriteFile APDU handlers, stream/record transfer windows, and Station file-generation revalidation at transfer time remain outstanding. No file bytes are read by this metadata projection.


## File ReadFile / WriteFile transfer contract

The supplied Niagara 4.7 `bacnet-rt.jar` was extracted and the bytecode of
`com.tridium.bacnet.stack.server.FileHandler`,
`javax.baja.bacnet.export.BBacnetFileDescriptor`,
`AtomicReadFileRequest` and `AtomicWriteFileRequest` was inspected.

The actual server `FileHandler` accepts **Stream Access only** for both
AtomicReadFile and AtomicWriteFile. Record Access requests are rejected with
BACnet Error class 5 / code 10 before the descriptor's file method is called.
The Rust server transfer contract therefore rejects Record requests; Record
support in a BACnet File descriptor is not evidence that this server handler
implements Record transfer.

For Stream Access, the server:
- Looks up the BACnet File Object Identifier and returns an object error when
  the descriptor does not exist.
- Requires a non-negative start position no greater than the current file size.
  A position beyond EOF and any negative position are rejected as invalid file
  start position (Error class 5 / code 11).
- For ReadFile, rejects requested octet counts above the signed 32-bit range
  with BACnet Reject. A zero-octet request is not explicitly rejected.
- For WriteFile, a zero-length octet payload is not explicitly rejected.
  A read-only underlying file returns write-access-denied (Error class 5 /
  code 5).
- Synchronizes on the File Descriptor while performing each read or write.
- For ReadFile, marks EOF when the remaining available bytes are less than or
  equal to the requested octet count, and returns the original start position
  with the data.

Important bytecode distinction: `BBacnetFileDescriptor.writeFile` itself has
an internal `start == -1` append branch and a zero-fill branch for offsets
past EOF. However, the network `FileHandler` rejects all negative positions
and every position greater than the descriptor's current size before invoking
that method. Those internal branches are therefore not reachable through the
AtomicWriteFile APDU path. Through the server APDU, writing at exactly EOF is
the supported append case. AVIC models the reachable network behavior, not
unreachable helper branches.

AVIC's Rust code remains a validated transfer/authority contract and plan;
it does not yet commit bytes to the Station File Store. APDU decode/ACK/Error
encoding, authenticated BACnet-only IPC, atomic Station-store commit with
generation/revision revalidation, audit integration and live client
interoperability remain outstanding.

## BACnet File Export Manager — extracted Workbench behavior

The Workbench bytecode for `BBacnetFileExportManager` and its nested
`Controller`, `Model`, `Learn`, `FileName`, `FileType`, `FileSize`
and `LastModified` classes is now inspected, not inferred from class names.

- The manager is attached to `BacnetExportTable` and `BacnetExportFolder`.
  Its Model includes `BBacnetFileDescriptor` and
  `BIBacnetExportFolder`; the only new learned type is
  `BBacnetFileDescriptor`.
- `doDiscover` resolves the Station `file:` space, opens the root path
  `^`, lists its files and seeds the Learn tree. Directories are expandable
  and their children are obtained by recursively calling `listFiles()`.
- The Learn table has four file columns: FileName uses
  `BIFile.getFileName()`; FileType uses `BIFile.getMimeType()`; FileSize
  uses `BIFile.getSize()`; LastModified uses
  `BIFile.getLastModified()`.
- When a file is learned, `toRow` takes the target export object's object
  type, asks `BBacnetExportTable.getNextInstance(type)` for the first free
  instance, sets the default component name from that Object Identifier,
  stores the file path as `FileExportOrd`, and sets BACnet Object_Name to
  the file basename.
- `getNextInstance` scans exported objects of the same object type, sorts
  their instance numbers and returns the first unoccupied non-negative
  instance starting at zero; it is not simply max(instance)+1.
- `isExisting` compares the learned file path Ord with the existing
  descriptor's object Ord after session-relative normalization.
- The manager's Controller extends Niagara's FolderController; Discover
  populates the Learn tree rather than opening a separate page.

AVIC has the descriptor registry and a preliminary metadata row projection,
but does not yet implement this Station file-space discovery tree, the
first-free instance allocator, file-Ord identity matching, or the complete
Workbench manager lifecycle. The manager UI and Station File Store adapter
remain outstanding.


## Niagara Atomic File error mapping

- Added `bacnet_server_file_error.rs` to preserve the error distinctions extracted from Niagara's server bytecode: unknown File Object -> Error (OBJECT, 31); unsupported Record Access -> Error (SERVICES, 10); negative or beyond-EOF start -> Error (SERVICES, 11); read-only write -> Error (SERVICES, 5).
- AtomicReadFile requested octet count above signed 32-bit range maps to Reject reason 6, not a SimpleError. This distinction is covered by tests.
- Stale Station binding/content revision, invalid persisted snapshot and revision exhaustion remain internal Station commit failures. They are deliberately not mislabeled as remote BACnet File errors and must never produce a success ACK.
- This is the Rust error translation boundary only. The C Worker still needs to encode these Error/Reject APDUs and receive the Rust result over the authenticated server RPC path.


## Niagara File descriptor WriteProperty error semantics

The extracted `BBacnetFileDescriptor.writeProperty(int,int,byte[],int)` bytecode distinguishes a missing exported file, invalid array access, read-only properties, invalid values and unknown property identifiers. The Rust File WriteProperty gate now preserves these protocol distinctions instead of collapsing every unsupported property into one internal error:

| Niagara condition | BACnet Error class / code |
|---|---:|
| Exported File object has no backing file | OBJECT / 1000 |
| Array index used on a property other than Property_List (371) | PROPERTY / 50 |
| File_Access_Method, File_Type, Modification_Date, Object_Identifier, Object_Type, Read_Only or Property_List write | PROPERTY / 40 |
| File_Size write on a read-only file | PROPERTY / 40 |
| Non-zero File_Size or invalid accepted value | PROPERTY / 37 |
| Unknown property identifier | PROPERTY / 32 |
| Underlying file I/O failure | DEVICE / 25 |

The writable property set remains exactly Archive (13), Description (28), Object_Name (77), and File_Size (42) with value zero only. The File_Size=0 path produces a new empty content snapshot and increments the content revision; it is a Station transaction proposal, not a disk write. The Station Store must durably commit descriptor and content together before C sends SimpleACK.

The property-index check follows Niagara's exception for Property_List (371): an index on any other property is rejected as PROPERTY / 50; Property_List itself remains non-writable and returns PROPERTY / 40. A missing File object is resolved before this array-index check.

The mapping is implemented in `bacnet_server_file_error.rs` and exercised by exact class/code regression tests. At this stage, `UnknownFileObject` covers an unresolved BACnet File descriptor; the Station `file:` Ord lookup that would detect a descriptor whose backing file has disappeared is not yet connected. Likewise, `FileStoreIo` defines the Niagara DEVICE / 25 translation, but the Station Store adapter that can produce this error is still outstanding. Authorization denial, audit failure, stale generation/lease, and Station persistence failures are not converted into BACnet File errors and cannot produce a success response.

**Evidence boundary:** these codes are from the extracted Niagara 4.7 BACnet runtime bytecode. The C Worker still does not dispatch inbound WriteProperty APDUs to this Rust gate; C↔Rust authenticated request/response transport and Station Store durability are still outstanding.


## File descriptor WriteProperty — Niagara bytecode recheck and Station commit

The supplied `bacnet-rt.jar` was re-opened and the bytecode of
`BBacnetFileDescriptor.writeProperty(int,int,byte[],int)` and
`com.tridium.bacnet.BacUtil.setObjectName(BComponent,Property,byte[])`
was inspected directly.

- A missing backing file is rejected first with OBJECT / 1000.
- An array index on any property except Property_List (371) is PROPERTY / 50.
- Archive (13) decodes BACnet Boolean and sets the Archive time to the current
  Niagara absolute time when true, or the default absolute time when false.
- Description (28) decodes CharacterString and sets the Description slot.
- File_Size (42) checks the underlying file's read-only flag, accepts only
  Unsigned zero, and truncates by writing an empty byte array. A non-zero value
  is PROPERTY / 37; read-only is PROPERTY / 40; I/O failure is DEVICE / 25.
- Object_Name (77) delegates to `BacUtil.setObjectName`. Its bytecode rejects
  only a null or zero-length decoded string before calling `BComponent.setString`.
  It contains no 255-byte limit and no duplicate-name scan. AVIC therefore
  rejects only the empty string here; it does not invent a stricter uniqueness
  rule for File Object_Name.
- File_Access_Method, File_Type, Modification_Date, Object_Identifier,
  Object_Type, Read_Only and Property_List writes return PROPERTY / 40;
  unknown property identifiers return PROPERTY / 32.

AVIC now routes a File-object WriteProperty through the Rust File descriptor
gate, the trusted file-write Authority callback, and
`StationBacnetFileStore::commit_descriptor_write`. The Store rechecks Station,
generation and content revision, persists the candidate descriptor and content
snapshot in one atomic envelope, appends the audit-chain event, and advances
the envelope revision for metadata writes as well as truncation. The dispatcher
updates its in-memory descriptor and returns ACK only after the Store commit
succeeds. The Station-local clock is shared with AtomicWriteFile and a poisoned
clock lock fails closed.

Regression tests cover an Archive metadata write and File_Size=0 truncation,
including content, descriptor revision and audit persistence. This is a
Rust-side WriteProperty route; File descriptor WritePropertyMultiple,
independent BACnet client interoperability and the full C APDU/Station-host
composition remain separate verification items.


## Atomic File C decode boundary and WritePropertyMultiple safety

The C APDU decoder now preserves Niagara FileHandler's protocol error classes
instead of converting every pre-dispatch failure into a generic missing-
parameter Reject:

- non-File object identifier: OBJECT / 31;
- Record Access against this Stream-only handler: SERVICES / 10;
- negative start position: SERVICES / 11;
- oversized transfer: Reject / 6;
- malformed service payload: Reject / 4.

These outcomes are encoded by the existing confirmed-service response path;
no ACK is generated for a decode failure.

File descriptor WriteProperty is committed through the dedicated Station
FileStore transaction. File descriptor items in WritePropertyMultiple are
currently failed closed by the dispatcher: the point-only WPM transaction
cannot atomically update one or more FileStore envelopes, so it must not
return a success ACK while leaving file descriptors or content unchanged.
Full Niagara-compatible File WPM support remains open until a Station-level
multi-file transaction can commit every descriptor/content/audit envelope
as one durable unit.

## Rust Station ReadRange dispatch boundary

- Added the ReadRange BACnet Server RPC service to the Rust Station dispatcher.
- The dispatcher accepts the typed Niagara Log Export request shape (TrendLog 20 / TrendLogMultiple 27; by position, sequence or time), resolves only against an explicitly attached Station-owned history runtime table, and returns the typed bounded ACK record set.
- Unknown log objects map to BACnet OBJECT/31. Invalid request encoding is rejected; unavailable history runtime and internal buffer failures fail closed.
- The Station Runtime owns the generation-checked history table and accepts records only through its configured history bindings. The C Worker registers the inbound ReadRange APDU handler at stack startup and forwards decoded requests to this Rust Station dispatch boundary. Production sampler scheduling, durable archive recovery and independent-client interoperability remain open.

## ReadRange wire-semantics correction

- Rechecked the Rust history query model against the pinned BACnet Stack ReadRange decoder and TrendLog handler used as the BACnet wire-semantics reference.
- ByPosition follows Niagara's history cursor, not sequence arithmetic: positive counts start at the requested row index (one-based; zero aliases the first row), while a negative count selects the final `abs(count)` supported rows. A position beyond retained rows is empty. Sequence gaps and 32-bit wrap do not alter row-position selection.
- The BACnet Stack decoder recognizes BySequence, but Niagara's `BBacnetNiagaraHistoryDescriptor.readRange()` rejects it with Reject reason 6. AVIC preserves the decoded request through the C↔Rust boundary and returns the same Reject; it does not expose a sequence-based query for this local-history export.
- ByTime carries one reference DateTime plus signed count, not a start/end interval. Niagara calls `timeQuery(reference, null)` for positive counts and `timeQuery(null, reference)` for negative counts, excludes equal timestamps, then returns the first N later rows or the last N earlier rows in chronological order. It does not delegate ByTime to the sequence scanner. AVIC now follows this direct time-query behavior.
- DateTime ordering compares calendar/time fields and does not sort by weekday. BACnet wildcard weekday is accepted for the request reference.
- Regression tests cover one-based position, backward position, out-of-range empty results, strict ByTime comparison, zero-count rejection, and the Niagara BySequence Reject reason 6.

## ReadRange APDU/RPC bridge

- The BACnet C Worker registers inbound confirmed handlers for ReadProperty, ReadPropertyMultiple, WriteProperty, WritePropertyMultiple, AtomicReadFile, AtomicWriteFile and ReadRange from `avic_bacnet_server_file_service_register()` during stack startup. It decodes each APDU, forwards a typed request through the Station RPC publisher and encodes the Rust-authorized response. This is separate from the outbound client ACK handlers also registered by `main.c`.
- For ByPosition/ByTime, Rust sets FIRST_ITEM/LAST_ITEM when any selected record matches the history database's first/last timestamp, matching Niagara's per-record boundary checks (not merely the first/last vector element). The internal sequence cursor uses different flags: FIRST_ITEM only when its first found sequence exactly equals the requested cursor; LAST_ITEM only when the cursor is exhausted. C preserves these flags for complete records, sets MORE_ITEMS when the next complete record exceeds the APDU budget, clears LAST_ITEM on truncation, and clears both boundary flags when zero records fit.
- C encodes TrendLog (object type 20) LogRecord values using the BACnet LogRecord wire structure: context DateTime [0], LogDatum [1], optional StatusFlags [2]. The supported primitive Datum variants are Null, Boolean, Real, Enumerated, Unsigned and Signed.
- This bridge deliberately fails closed for TrendLogMultiple (27): its distinct BACnet LogMultipleRecord/reference structure is not approximated by a TrendLog LogRecord. TrendLogMultiple returns a Services/Other error until its reference/value sequence is implemented. TrendLog Text Datum is supported as the BACnet LogDatum ANY [10] choice containing an application CharacterString.
- BACnet ReadAll remains a distinct `read_all` operation across the C↔Rust RPC boundary; it is not rewritten as ByPosition. The extracted `BacnetTrendLogUtil.readRangeAll()` obtains the history's first timestamp, queries that timestamp to obtain the first sequence number, reads the database record count, and delegates to the internal sequence scanner with that cursor/count and the APDU data budget. AVIC follows the same cursor selection: choose the earliest history timestamp, take its record sequence number, and scan forward with wrap-aware sequence arithmetic. This internal scan does not expose BACnet BySequence as a client request; the public local-history descriptor still rejects BySequence with Reject reason 6. The C Worker preserves the ReadAll-specific ACK shape (no fabricated FirstSequenceNumber; the ACK does not echo the request's range-choice field) and retains whole-record APDU truncation. Remaining parity cases include sequence gaps, unsupported history rows, and exact FIRST_ITEM/LAST_ITEM behavior when no record fits. Production Station history sampler scheduling and an independent BACnet/IP client round trip remain to be verified.

## Station ownership of ReadRange history

- ReadRange now resolves from `StationRuntime` itself; the dispatcher no longer owns a detached copy of history buffers.
- Station accepts the validated Niagara Log Export table only while Prepared and rejects any history binding whose Station ID or Generation differs from the active deployment.
- The Station history sampler appends records through `append_bacnet_history_record`; each sample is checked against the exact configured history identity and Generation before the buffer changes.
- A Generation transition discards the old in-memory TrendLog buffers. This is deliberately separate from the durable History Archive: persistent archive recovery/retention and production sampler scheduling still need integration.

## Niagara LogRecord wire-shape verification

- Re-inspected the actual Niagara 4.7 `BBacnetLogRecord.writeAsn/writeLogDatum` bytecode in `bacnet-rt.jar`. A LogRecord always writes DateTime [0], LogDatum [1], and StatusFlags [2], including a zero-valued StatusFlags bit string.
- Corrected the C bridge to consume Rust's actual internally tagged `BacnetLogValue` JSON shape (`kind` + `value`), not an invented externally tagged shape.
- Text values now use Niagara's LogDatum ANY [10] choice containing an application CharacterString. Null, Boolean, Real, Enumerated, Unsigned and Signed use their corresponding context choices. The C fixture now uses the exact Rust serde representation and exercises Text + nonzero StatusFlags.

## Niagara sequence counter wrap

- The extracted Niagara `BacnetTrendLogUtil.incrementSequenceNumber` increments the sequence counter and wraps values above `0xFFFFFFFF` back to 1.
- Rust history now validates BACnet's nonzero unsigned 32-bit sequence range, stores `Total_Record_Count` as the current sequence counter, and compares sequence references with wrap-aware serial arithmetic.
- Regression coverage includes a buffer spanning `0xFFFFFFFE, 0xFFFFFFFF, 1, 2`, forward/backward BySequence reads, and ByPosition across the wrap.

- Invalid sequence values 0 and values above `0xFFFFFFFF` are rejected before mutating a TrendLog buffer.

## Niagara ReadRange response sizing and request variants

- The extracted `BBacnetTrendLogDescriptor.readRange` bytecode reserves 17 bytes for ByPosition/ReadAll and 22 bytes for ByTime/BySequence before adding LogRecord bytes. The C Worker now uses those same bounds against the client's negotiated `max_resp`.
- When the client limit cannot fit the next complete LogRecord, the server returns the records that fit, sets `MORE_ITEMS`, and does not falsely set FIRST_ITEM/LAST_ITEM when zero records fit.
- C regression tests now cover BySequence, ByTime (including wildcard weekday), and bounded-response truncation in addition to ByPosition and Text LogDatum.
- Niagara's ByPosition index zero resolves to the first buffered row. Rust now selects by retained row index, not by synthesizing a contiguous sequence number; negative counts follow the Niagara bytecode path that selects the final N rows.

## Niagara TrendLog export scope

- The extracted `BBacnetNiagaraLogExportManager` builds local `BBacnetTrendLogDescriptor` objects for Niagara histories (object type 20). The separate `BBacnetTrendLogMultipleImport` and `BBacnetTrendLogMultiple` configuration are remote-import surfaces, not local Log Export objects.
- AVIC Station therefore rejects TrendLogMultiple descriptors in the Niagara-compatible export table. A ReadRange request for object type 27 returns OBJECT/31 (unknown object), not a fabricated LogRecord or a generic service failure.


## Trend Log ReadProperty configuration projection

- The actual Niagara local-history export type is `BBacnetNiagaraHistoryDescriptor`, created by `BBacnetNiagaraLogExportManager$Learn.toTypes()`. This is distinct from the separate `BBacnetTrendLogDescriptor` used for generic BACnet Trend Log extensions.
- The AVIC history export registry accepts only object type 20 (TrendLog). TrendLogMultiple (27) is not emitted by this Niagara manager as a local-history server export; AVIC rejects it before Object_List publication.
- Niagara's REQUIRED properties for the local-history descriptor are Object_Identifier (75), Object_Name (77), Object_Type (79), Enable (133), Stop_When_Full (144), Buffer_Size (126), Log_Buffer (131), Record_Count (141), Total_Record_Count (145), and Event_State (36).
- Niagara's baseline optional properties are Description (28) and Log_Interval (134). Alarm-related optional properties are added only when a Niagara Trend Log alarm extension is configured.
- Enable (133) and Log_Buffer (131) are in REQUIRED_PROPS but Niagara ReadProperty returns Property Not Supported (2/27) for both. Log_Buffer data is obtained through ReadRange. Stop_When_Full comes from the Niagara history FullPolicy; Buffer_Size comes from history capacity; Record_Count is the database record count; Total_Record_Count is the last sequence number; Event_State is Normal (0) when no alarm extension exists.
- AVIC now maps those exact identifiers and error semantics. Live Station-owned buffer status supplies Buffer_Size, Record_Count and Total_Record_Count. The current AVIC history descriptor models irregular collection, so Log_Interval is 0; a periodic interval must be added to the export contract before a non-zero value can be reported.
- Property_List omits the three BACnet mandatory properties (75, 77, 79). It therefore contains 9 entries: 7 non-mandatory required properties plus 2 baseline optional properties. RPM REQUIRED returns 10, OPTIONAL returns 2, and ALL returns 12 after unioning REQUIRED with Property_List.
- Niagara's `BBacnetNiagaraHistoryDescriptor.readRange()` supports ByPosition (3), ByTime (7), and ReadAll (-1). It rejects BySequence (6) with Reject reason 6. AVIC's local-history ReadRange dispatcher now follows this boundary.
- Regression tests cover the exact Property_List and selector cardinalities, mandatory-property omission, unsupported Enable/Log_Buffer reads, live history counters, and BySequence rejection. The C RPM ACK encoder now preserves the Niagara Property Not Supported code (2/27) instead of collapsing it to Unknown Property (2/32). The C APDU tests cover ReadRange encoding and its supported request forms.

## Niagara Log Export boundary: TrendLog vs TrendLogMultiple

The ZIP class inventory contains both TrendLog and TrendLogMultiple runtime/configuration types, but the Workbench manager's actual `Learn.toTypes()` method returns only `BBacnetNiagaraHistoryDescriptor.TYPE` for local histories. Its static object identifier is BACnet TrendLog (20). The separate `BBacnetTrendLogMultiple` class is not the local-history export descriptor. The AVIC registry therefore rejects type 27 rather than publishing an object that this manager would not create.

## Direct Niagara bytecode verification — BBacnetNiagaraHistoryDescriptor

The original `niagara.zip` was opened and the nested `bacnet-rt.jar` class `javax.baja.bacnet.export.BBacnetNiagaraHistoryDescriptor` and Workbench class `BBacnetNiagaraLogExportManager$Learn` were inspected with `javap -p -c`. The latter's `toTypes()` returns the Niagara History Descriptor type, confirming this is the correct implementation target for local history export.

The class's `REQUIRED_PROPS` array is exactly:
`75, 77, 79, 133, 144, 126, 131, 141, 145, 36`.

Its baseline `getOptionalProps()` contains Description (28) and Log_Interval (134). When a `BBacnetTrendLogAlarmSourceExt` is present, it additionally exposes Notification_Threshold (137), Records_Since_Notification (140), Last_Notify_Record (173), Notification_Class (17), Event_Enable (35), Acked_Transitions (0), Notify_Type (72), Event_Time_Stamps (130), Event_Message_Texts (351), and Event_Detection_Enable (353).

The bytecode confirms ReadProperty semantics: Enable (133) and Log_Buffer (131) return Property Not Supported (2/27); Stop_When_Full (144) reads the history FullPolicy; Buffer_Size (126) reads configured history capacity (record-count capacity, storage capacity, or UINT32_MAX when unbounded); Record_Count (141) reads the History Database count; Total_Record_Count (145) returns Last_Seq_Num; Event_State (36) is Normal without an alarm extension and maps the alarm state when one exists. Log_Interval (134) returns 0 for irregular collection or the configured interval in hundredths of a second.

The class's ReadRange implementation supports ByPosition, ByTime and ReadAll. BySequence is explicitly rejected with Reject reason 6. Niagara's ByTime implementation excludes records whose timestamp equals the reference. Positive counts select records strictly after it; negative counts select records strictly before it. AVIC follows Niagara's two-stage query: it selects the timestamp anchor first, then scans from that row's sequence number. This distinction matters when source timestamps and sequence order diverge; the response follows the sequence cursor rather than re-sorting every matching timestamp. The AVIC server implementation follows the local-history manager's semantics rather than borrowing the behavior of the separate generic `BBacnetTrendLogDescriptor`.

## Live TrendLog counters in ReadProperty/RPM

The Station Runtime exposes a generation-owned history buffer status snapshot. The BACnet dispatcher uses it for Buffer_Size (126), Record_Count (141) and Total_Record_Count (145), for both ReadProperty and RPM. Total_Record_Count is the last sequence number, not the current ring-buffer length. Enable (133) is deliberately not synthesized: Niagara returns Property Not Supported. Event_State currently returns Normal because AVIC has not yet connected a Niagara-compatible alarm extension to this export. Log_Interval currently returns 0 for the AVIC irregular-history contract.

## Direct Niagara bytecode verification — File Export

The original `bacnet-rt.jar` class `BBacnetFileDescriptor` exposes a File object (type 10) with required properties `75,77,79,43,42,71,13,99,41` and optional Description (28). Its stream read implementation seeks to the requested offset, returns at most the requested octets and sets EOF when the remaining available bytes fit in the requested window. Its write implementation supports in-place overwrite and zero-fill when called directly, but the network `FileHandler` validates the APDU first.

The `FileHandler` bytecode confirms the network server accepts Stream Access only for AtomicReadFile/AtomicWriteFile; Record Access returns File Access Denied (class 5, code 10). Both services reject negative starts and starts beyond File_Size (class 5, code 11), and reject transfer sizes beyond signed 32-bit range. The existing AVIC File transfer path intentionally matches these network-level restrictions: Stream only, non-negative bounded offsets, snapshot/revision fencing, and atomic Station-side commit for writes. The descriptor's internal `-1` append case is not reachable through the Niagara network handler and must not be exposed as an APDU feature.

This verifies the current AVIC File service boundary against `FileHandler.processAtomicReadFileRequest`, `processAtomicWriteFileRequest`, and `BBacnetFileDescriptor.readFile/writeFile`. Record Access remains explicitly unsupported rather than being silently treated as Stream Access.


The RPM selector path also follows the extracted Niagara property-list rule: Property_List omits Object_Identifier, Object_Name and Object_Type, while ALL expands the union of the object's REQUIRED properties and Property_List. AVIC now builds that union required-first, without duplicates. Niagara local-history TrendLog Property_List contains 9 entries (7 non-mandatory required plus 2 baseline optional), REQUIRED returns 10 entries, OPTIONAL returns 2, and ALL returns 12 including the three mandatory properties. Regression tests lock all three cardinalities and verify mandatory-property exclusion from Property_List.

## Niagara bytecode correction — ReadRange cursor and flags

Direct inspection of `BBacnetNiagaraHistoryDescriptor.readRangeByPosition/readRangeByTime` and `BacnetTrendLogUtil.readRangeBySequence/findBeginRecord` corrected earlier assumptions:

- ByPosition is a history cursor row-index operation. Positive count skips to the requested row index and emits forward; index zero aliases the first row. The negative-count bytecode branch collects the final `abs(count)` supported rows. It does not derive a target from the sequence counter.
- ByTime uses the history database time query directly, excludes rows equal to the reference, selects the first N later rows or final N earlier rows, and preserves chronological query order. It is not a sequence-anchor operation.
- The internal sequence scanner is distinct from the public Niagara local-history BySequence request (which is rejected with Reject reason 6). For positive count it scans to the first sequence >= reference. For negative count it computes `reference + count + 1`, scans to the first sequence >= that target, and emits forward. Sequence gaps therefore skip to the next existing row; they are not treated as missing records to synthesize.
- Sequence FIRST_ITEM is set only when the first found row exactly matches the requested cursor; LAST_ITEM is set only when advancing the cursor proves there are no more rows. Niagara checks cursor exhaustion after appending the current row, including when the requested count has just been reached.
- ByPosition/ByTime FIRST_ITEM and LAST_ITEM are instead set when an encoded row matches the database's first/last timestamp. APDU sizing is whole-record: a row that exceeds the remaining budget is rolled back, MORE_ITEMS is set, and that rejected row does not contribute boundary flags.

AVIC now implements the corrected ByPosition row-index behavior, chronological ByTime selection, gap-aware negative sequence cursor, and timestamp-boundary flags. C APDU truncation preserves whole records and clears LAST_ITEM on partial output; when no record fits, both FIRST_ITEM and LAST_ITEM are cleared. Remaining verification includes unsupported Niagara history row types, production sampler scheduling, durable archive recovery and independent BACnet/IP interoperability.

## COV outbound delivery ownership — lease/recovery boundary

- Rust Station now assigns a monotonically increasing delivery ID when a pending COV candidate is claimed for transport. The claim moves the candidate into a Station-owned in-flight map instead of treating dequeue as successful delivery.
- A Worker transport failure can return the exact candidate/source revision to the front of its recipient queue. A lease timeout requeues it, allowing a restarted Worker to request the work again. Duplicate/late completion IDs are inert because only an extant in-flight ID can complete.
- Only successful completion of the delivery ID advances the subscription's last-delivered baseline.
- Completion validates and commits the publisher baseline before removing the in-flight lease; a stale/invalid completion therefore leaves the lease recoverable until timeout rather than silently dropping the candidate. Subscription cancellation and Station-generation expiry remove both pending and in-flight work; the Station validates the subscription revision and lease before exposing a claim.
- Queue and lease structures are serializable, but this commit does not yet connect them to the Station WAL/recovery store. Process-restart durability, authenticated Worker poll/complete RPC, C-side Confirmed/Unconfirmed Notification APDU transmission, invoke-ID/ACK tracking, retry backoff and independent BACnet/IP round-trip remain open. The legacy candidate-only dequeue API also remains for existing callers and must not be used by the outbound Worker path.


## Global Niagara BACnet audit

The full cross-subsystem review is maintained in [BACnet-Niagara-Global-Parity-Matrix.md](BACnet-Niagara-Global-Parity-Matrix.md). It covers runtime, network/routing, BBMD/BDT/FDT, Device/Point/Config Managers, discovery, object/property services, COV, file, calendar, schedule, history, alarms/events, virtual objects, overrides, diagnostics and Workbench/UX. Its status labels distinguish Rust models from protocol-wired and independently verified behavior; it is the controlling checklist for global BACnet closure.


Global integration map: [BACnet-Server-Integration-Architecture.md](BACnet-Server-Integration-Architecture.md).
