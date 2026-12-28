# Niagara BACnet Point Manager — extracted behavior contract

Source archive: `niagara.zip` (Tridium Niagara 4.7).
Inspected archives: `bacnet-wb.jar`, `bacnet-ux.jar`, `bacnet-rt.jar`.
This document records behavior read from the archive's shipped UX JavaScript and class bytecode. It is a semantic porting reference; do not copy Niagara Java implementation into AVIC.

## 1. Point Manager table

The Workbench manager declares 18 data columns (plus the row icon in the HTML5 table):

1. Path
2. Name
3. Type
4. Out
5. Enabled
6. Object ID
7. Property
8. Index
9. Tuning Policy
10. Data Type (ASN)
11. Read Status
12. Write Status
13. Device Facets
14. Facets
15. Conversion
16. Read Value
17. Write Value
18. Fault Cause

Evidence:
- `bacnet-ux.jar!/rc/wb/mgr/model/BacnetPointManagerModel.js` — `makeColumns()`.
- `bacnet-wb.jar` class `com.tridium.bacnet.ui.point.BBacnetPointManager` — fields `colPath` through `colFaultCause` (18 manager columns).
- HTML Learn table is separate and has icon, Object Name, Object ID, Property Identifier, Index, Value, Description:
  `bacnet-ux.jar!/rc/wb/mgr/model/BacnetPointLearnModel.js`.

The point manager model creates a type-specific BACnet proxy extension:
- NumericPoint/NumericWritable -> BacnetNumericProxyExt
- BooleanPoint/BooleanWritable -> BacnetBooleanProxyExt
- EnumPoint/EnumWritable -> BacnetEnumProxyExt
- StringPoint/StringWritable -> BacnetStringProxyExt

Evidence: `BacnetPointManagerModel.js`, `newInstance()`.

## 2. Learn candidate type selection (exact rules)

Evidence:
- HTML5 implementation: `bacnet-ux.jar!/rc/wb/mgr/BacnetPointUxManager.js`, `getTypesForDiscoverySubject()`, `addTypes()`.
- Workbench implementation: `bacnet-wb.jar`, `com.tridium.bacnet.ui.point.PointLearn.toTypes()` and `addNumericTypes/addBooleanTypes/addEnumTypes/addStringTypes`.

First determine whether writable types are preferred:
- BACnet object type ordinals 1 (analogOutput), 4 (binaryOutput), and 14 (multiStateOutput): writable first.
- Other object types: read-only first unless a specific array-element rule below says otherwise.

Then use the discovered property's ASN type:
- NULL (0), BACnet list (-1), constructed data (-3): no Learn point candidates.
- BOOLEAN (1): Boolean pair.
- UNSIGNED (2) or INTEGER (3): Enum pair, then Boolean pair.
- REAL (4) or DOUBLE (5): Numeric pair.
- ENUMERATED (9): Enum pair; additionally Boolean pair when PropertyInfo type is `bacnet:BacnetBinaryPv`.
- BACnet ARRAY (−2): only when array index > 0. For array elements:
  - AnalogOutput/AnalogValue (object ordinals 1/2): Numeric, Boolean, Enum; writable first for all.
  - BinaryOutput/BinaryValue (4/5): Boolean, Enum, Numeric; writable first for all.
  - MultiStateOutput/MultiStateValue (14/19): Enum, Numeric, Boolean; writable first for all.
  - Other objects: Numeric, Boolean, Enum; read-only first.
- Other ASN types: no numeric/boolean/enum candidate.
- String pair is appended last for the supported non-null cases; it is read-only first, including output objects.

For each pair the order is either:
- writable-first: NumericWritable, NumericPoint (and equivalent Boolean/Enum/String pair);
- read-only-first: NumericPoint, NumericWritable (and equivalent pair).

The candidate list is a set of choices offered to the engineer, not proof that the remote property is writable. Do not equate object-name suffix or ASN scalar type with confirmed device write support.

## 2a. Learn strategy metadata is not one interchangeable field

The C Worker computes `rpm_plan_mode` once from the device's negotiated RPM support, segmentation capability, and local/remote maximum APDU before it starts the paged reads. It describes the device-level execution plan (`grouped`, `segmented_response_single_then_grouped`, or `individual_read_property`), not a page-local choice. It must remain a concrete plan mode and must not be forced to `mixed`.

By contrast, `object_name_strategy` and `learn_properties_strategy` describe the actual read strategy selected by their respective page/batch readers. Those are the fields that can legitimately aggregate to `mixed` when payload sizes cause different page-local choices.

Evidence: `bacnet-c-worker/src/main.c`, `do_enumerate_point_objects()`: `rpm_plan_mode` is set from `avic_bacnet_rpm_plan_create()` before `read_object_names()` and `read_learn_discovery_properties()` return their separate strategy outputs.

## 3. Proposed point values and priority-array behavior

Evidence: `BacnetPointUxManager.js`, `getProposedValuesFromDiscovery()`, `checkWritablePrioritized()`, `setPointFacetsFromDiscovery()`.

For a learned point Niagara proposes:
- Name = Object_Name when available, otherwise Object Identifier; for non-Present_Value properties append the property identifier; for array elements append `_<index>`; replace slash in the resulting name with dot.
- Proxy objectId, propertyId and optional propertyArrayIndex.
- Initial readStatus = `unsubscribed`.
- Initial writeStatus = `readonly`; set to `writable` only when selected control point type is a `*Writable`.
- Data type from PropertyInfo when available.
- Facets copied according to PropertyInfo facet policy; deviceFacets preserves device facets, while the point's ordinary facets have Niagara's `priPV` facet removed.
- Enum facets use the declared enum range, or the device Enumeration_List range for extensible enums.

Priority behavior:
- For AnalogOutput, BinaryOutput and MultiStateOutput writable candidates, Niagara considers the point priority-array-managed directly.
- For AnalogValue, BinaryValue and MultiStateValue writable candidates, Niagara calls the Learn job's `checkForPriorityArray(objectId)` network check.
- When that check says priority array is used, proposed `enabled=false`; otherwise the writable point is not disabled by this rule.
- Non-writable point candidates are not priority-array-managed by this check.

The check is Niagara's `ReadProperty(Priority_Array, arrayIndex=0)` operation: a successful read means the array exists. AVIC additionally classifies the BACnet Error response so a failed read is not mistaken for an absent property:
- `present`: successful index-zero read.
- `absent`: only BACnet Error class `PROPERTY` (2), code `UNKNOWN_PROPERTY` (32).
- `unknown`: timeout, access-denied, abort, reject, malformed response, local failure, or any other error.

Only `present` and explicitly confirmed `absent` complete the check. `unknown` remains read-only. This preserves Niagara's decision while preventing transport or authorization failures from being treated as proof that the object is not commandable.

## 4. Runtime write model

Evidence from `bacnet-rt.jar`:
- `javax.baja.bacnet.point.BBacnetProxyExt` declares properties `readStatus`, `writeStatus`, `writeValue`, actions `forceRead` and `forceWrite`, and `write(Context)`.
- `javax.baja.bacnet.enums.BBacnetWriteStatus` has states: idle, inProgress, successful, failed.
- `javax.baja.bacnet.point.PointCmd` has WRITE_POINT command and coalescing support.
- `com.tridium.bacnet.services.confirmed.WritePropertyRequest` and `WritePropertyMultipleRequest` are present in BACnet runtime.

The inspected `BBacnetProxyExt.write(Context)` bytecode:
- obtains the active write priority level;
- copies the current writeValue for the command;
- for prioritized-present-value points, carries the active level and tracks the last write level;
- for the priority-array relinquish case (active level sentinel 17 and null write value), sends a null command value rather than treating it as a normal scalar write;
- posts a WRITE_POINT `PointCmd` to the BACnet network's asynchronous write queue;
- catches failures and sets write-failure status.

The source archive was re-opened directly for this implementation: `bacnet-rt.jar` (`BBacnetProxyExt.write(Context)` and `PointCmd`) plus `bacnet-ux.jar` (`BacnetPointManagerModel.js` and `BacnetPointLearnModel.js`). The important sequencing details are:
- `BBacnetProxyExt.write(Context)` treats active-level sentinel 17 plus a NULL status value as a relinquish request only when the point is a Priority_Array point (or the configured prioritized-present-value exception applies).
- It posts `WRITE_POINT` to `BBacnetNetwork.postWrite`; protocol I/O is not performed inline in the property-change callback.
- `PointCmd` coalesces pending writes for the same proxy command, sends a new scalar value at the new level 1..16, then clears the previous `lastWriteLevel` with BACnet NULL when that level differs.
- On success it calls `writeOk` and sets writeStatus to OK; protocol exceptions go through `writeFail`.

AVIC now persists a Station-owned per-point `lastWriteLevel`, the last confirmed typed value, and each in-flight transition in a checksummed/fsynced priority WAL. A normal priority change writes and independently verifies the new slot first, then issues a separately admitted/reserved BACnet NULL write to the previous level and independently verifies that old slot is NULL. Manual Relinquish is accepted only for the currently Station-owned level; it cannot clear an arbitrary priority slot belonging to another writer.

After an ambiguous result or Station restart, Host Control does not replay the write blindly. Before the next write it reads Priority_Array length (index 0), then the persisted requested and previous slots, and requires all observations to come from the same Worker generation. It compares the typed slot values with the values persisted by Station. If the new write landed and the old slot still contains AVIC's previous value, it performs the missing NULL relinquish; if the new write did not land but the old slot still matches, it retains the previous ownership. Any ambiguous combination keeps the point blocked. Per-point command coalescing is not yet implemented; concurrent writes are serialized and a second write is rejected while a transition is in flight.

The inspected bytecode establishes the Niagara scheduling and relinquish semantics. AVIC now has a concrete outbound command implementation: the API/Point Manager submits a typed request; Host Control verifies the signed Station Artifact binding, asks the command-admission authority for LEASE/ARB/VALID evidence, durably reserves the command, and dispatches through the authenticated Worker command channel. The C Worker sends BACnet WriteProperty, waits for the correlated SimpleACK/error/timeout, independently reads the selected Priority_Array slot and validates the typed wire value, then separately reads Present_Value and publishes the effective value into Station Runtime.

For a relinquish, AVIC encodes BACnet application NULL at the selected priority 1..16. It then independently reads Priority_Array at that exact one-based slot and requires the returned value to be NULL before accepting the relinquish result. Present_Value is read separately after that check; it may now reflect a lower-priority command or the relinquish default, so it must not be compared to the NULL request value.

## 5. Current AVIC implementation status

The following pieces are implemented in the canonical BACnet line:
- The HTML Point Manager exposes Write and Relinquish actions only for imported ReadWrite whole Present_Value points on supported object types. Output objects use their intrinsic Priority_Array; value objects require a live probe classified as either present or explicitly absent. Unknown probe outcomes remain read-only.
- The Engineering API validates the authenticated principal's point-write scope, project/station access, BACnet object type, priority and typed scalar/NULL value.
- Host Control verifies that the exact point/object/property tuple belongs to the provisioned signed Station Artifact and that the Worker session, generation and fencing epoch are current.
- LEASE → ARB → VALID admission is performed before the durable Station command reservation.
- The C Worker encodes supported scalar values and BACnet NULL, sends WriteProperty at the selected priority, checks the protocol result, reads the selected Priority_Array slot for every scalar write and relinquish, then independently reads Present_Value and publishes the effective readback to Station Runtime.
- Station Runtime durably owns lastWriteLevel and typed slot values; Host Control automatically reconciles interrupted old/new slot transitions from fresh same-generation Priority_Array reads before allowing another write.
- Manual Relinquish is restricted to the Station-owned lastWriteLevel; a caller cannot release a foreign priority slot.
- The API returns success only when it receives a correlated ACK and a readback; the UI refreshes the Station Runtime snapshot instead of trusting the pre-command Learn cache.

**Production gate still open:** `DriverAdmissionAuthority::point_command_admission` has a fail-closed default. The current concrete admission provider is test-only; the Linux provisioning composition accepts an authority from its startup caller, but the runtime-host executable does not yet construct a production provider from persisted users/roles/grants, operator leases, live arbitration and canonical Point Contracts. Consequently the protocol path is implemented, but production writes must remain denied until that provider and its durable audit decision are wired. Do not replace it with a permissive fallback or test authority.

The separate incoming BACnet Server WriteProperty dispatcher also remains fail-closed until its point-write gateway is connected without blocking the Station owner thread or re-entering the same Worker command loop.

### Priority_Array probe result classification (2026-12-24)

The active C Worker still performs the Niagara-compatible single-element probe at property 87, array index 0. Its response now includes `state` (`present`, `absent`, or `unknown`) plus the BACnet error class/code. The Station/UI model trusts only the normalized state; the legacy boolean-only `supported=false` response is deliberately treated as unknown. Regression coverage verifies that confirmed absence can be commandable while failed/unknown probes stay read-only.

Exact-head BACnet C Worker and HTML5 CI for this change are pending; no build/test PASS is claimed until those workflows complete.

## 6. Remaining implementation and test gates

Niagara Learn table parity update (2026-12-23):
- The AVIC nested Point Discover property view now presents the seven Niagara Learn columns in the same order: icon, Object Name, Object ID, Property Identifier, Index, Value, Description.
- Read status, ASN type and applicable device facets remain available as value-cell diagnostic metadata; array elements remain an explicit child expansion and are not flattened into scalar properties.
- The separate object-level overview table remains an AVIC navigation aid; it is not represented as the Niagara seven-column property Learn table.
- This closes the Learn column-layout mismatch only. It does not complete all Point Manager semantics or prove runtime parity.

1. Build the production command-admission provider from trusted persisted identity/role/grant data, expiring operator leases, live arbitration/OWN state and canonical Point Contracts; persist allow/deny audit by command ID.
2. Connect that provider in the actual Runtime Host production composition. Do not use caller-supplied principal/role strings as proof of authorization.
3. Preserve Niagara's asynchronous WRITE_POINT behavior and implement per-point command coalescing. The lastWriteLevel transition (new priority write followed by NULL clear of the previous priority) and durable restart reconciliation are now implemented; concurrent writes currently fail closed as PointBusy rather than coalescing.
4. Expand C Worker/simulator and Host integration tests for supported/unsupported Priority_Array, all scalar ASN/object compatibility, BACnet NULL relinquish at each priority, selected-slot mismatch, higher-priority override of Present_Value, device error, timeout, stale Worker generation during recovery, lease loss and duplicate command IDs.
5. Complete the separate incoming BACnet Server WriteProperty/WPM bridge with correlation, durable pending state, timeout/restart behavior and no same-worker deadlock.
6. Verify Point Manager's 18 data columns and Learn's seven columns separately; don't conflate the two tables.
