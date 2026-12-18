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

This is not equivalent to assuming every writable value object has a Priority_Array. The remote property must be checked.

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

The protocol execution, ACK/error handling and actual priority encoding must be mapped from the runtime stack classes before implementing the AVIC C Worker. Presence of WriteProperty request classes alone is not proof of AVIC write support.

## 5. Confirmed AVIC parity gaps at audit time

Observed in AVIC source on `work/bacnet-manager-contracts`:
- `avic-engineering-api/src/lib.rs`: candidate validation maps only `BNumericPoint`, `BBooleanPoint`, `BEnumPoint`, `BStringPoint`; writable Niagara candidate names are rejected.
- The import/store path creates physical points as Input / ReadOnly.
- Point Manager's write-value cell is disabled.
- Host Control rejects write payloads.
- BACnet C Worker `main.c` advertises read capabilities only, reports `write_supported=false`, and explicitly returns `WRITE_DISABLED` for `write` and `write_point`.

Therefore do not turn on the UI write cell or mark station points ReadWrite until the complete path exists:
HTML/Point Manager -> authenticated Rust command + Authority/OWN/Lease/Priority/Fencing -> Worker IPC -> C BACnet WriteProperty -> correlated ACK/error -> Station Runtime readback/status/audit.

## 6. Required AVIC implementation and test cases

1. Port the Learn type matrix above exactly, including order and array-index behavior.
2. Keep candidate availability separate from confirmed writability.
3. Validate writable candidate/property compatibility and output/value object rules on import.
4. Persist the correct writable engineering point type and BACnet proxy metadata only when the command path is implemented; never silently downgrade a requested Writable type to ReadOnly.
5. Implement WriteProperty value encoding for supported scalar types, priority 1..16, relinquish semantics, confirmed ACK/error/timeout, and readback reconciliation in the C Worker/Rust runtime boundary.
6. Gate writes through AVIC command ownership, authority, lease, fencing/generation, role permissions, and audit.
7. Test input/output/value objects, supported/unsupported Priority_Array, each scalar ASN type, invalid type/value pairs, priority writes, relinquish, device error, timeout, stale generation, lease loss, and readback mismatch.
8. Verify Point Manager's 18 data columns and Learn's seven columns separately; don't conflate the two tables.
