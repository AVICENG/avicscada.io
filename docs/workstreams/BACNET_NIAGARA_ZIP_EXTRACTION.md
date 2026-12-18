# BACnet — Niagara ZIP extraction and AVIC parity contract

**Source inspected:** `niagara.zip`, Tridium Niagara 4.7. The source archive was opened directly; this document records extracted module resources and class-bytecode behavior, not guesses from class names.

## 1. Archive scope and source of truth

The archive contains 82 top-level entries, including the BACnet modules below. The inventory report records 81 JAR modules overall.

| Module | Version | Extracted role |
|---|---:|---|
| `bacnet-rt.jar` | 4.7.110.26 | BACnet object model, discovery jobs, protocol stack, proxy extensions, schedules and histories |
| `bacnet-wb.jar` | 4.7.110.26 | Classic Workbench managers, Learn algorithms, row construction and manager controllers |
| `bacnet-ux.jar` | 4.7.110.32 | HTML5/UX manager bindings, Learn table models, editors, JavaScript commands |
| `bacnetUtil-rt.jar` | 4.7.110.26 | Per-device protocol overrides, pooled/periodic points and metrics |
| `bacnetAws-rt/wb/ux.jar` | 4.7.110.26/.32 | Separate AWS extension family |
| `bacnetOws-rt/wb/ux.jar` | 4.7.110.26/.32 | Separate OWS extension family |
| `bacnetMigrator-wb.jar` | 4.7.110.26 | OWS/WS-to-AWS migration tooling |

The BACnet runtime descriptor contains 312 declared Baja types and 696 classes. Workbench contains 41 declared types and 157 classes. The UX module contains 44 declared types and 45 classes. The counts are inventory facts; they do not imply that every class is needed in AVIC.

The runtime object-type catalogue `com/tridium/bacnet/objectTypes.xml` contains **43 BACnet object definitions and 1,169 property definitions**. It is not a short hand-written list of common points. AVIC must retain the full property metadata model and vendor override path.

**Current AVIC coverage gap discovered during the source-to-code comparison:** `bacnet_object_type_metadata.h` already contains the required-property lists for all 43 object types, but its detailed `PropertyInfo` table currently has only **303 rows across the 9 primary Analog/Binary/Multi-state Input/Output/Value types**. The Niagara XML has 1,169 property definitions. The Rust API now handles a missing property record as Niagara's Unknown Proprietary PropertyInfo (ASN -6), offering String Point/Writable instead of aborting Learn as Unavailable. This is a safe Niagara-style fallback, not a claim that the remaining 866 metadata rows or vendor-specific object-type overrides are complete.

## 2. Contextual manager attachment — no standalone Discover page

The `bacnet-ux.jar/META-INF/module.xml` agent declarations bind managers to engineering objects:

| Niagara UX manager | Attached to |
|---|---|
| `BacnetDeviceUxManager` | `bacnet:BacnetNetwork`, `bacnet:BacnetDeviceFolder` |
| `BacnetPointUxManager` | `bacnet:BacnetPointDeviceExt`, `bacnet:BacnetPointFolder` |
| `BacnetConfigUxManager` | `bacnet:BacnetConfigDeviceExt`, `bacnet:BacnetConfigFolder` |

Other agents attach `DiscoveryNetworksEditor` to `DiscoveryNetworks`, `BacnetProxyExtTypeExt` to `BacnetProxyExt`, and `DiscoveryPointTypeExt` to `DiscoveryPoint`.

**AVIC consequence:** Discover, Device Learn, Point Learn and Config Learn are contextual manager operations on the selected network/device/folder. They are not a separate destination page. The manager selection, current engineering object and submitted job remain linked.

## 3. Device Manager — extracted HTML5 model

Source: `bacnet-ux.jar/rc/wb/mgr/model/BacnetDeviceMgrModel.js`.

The exact 19-column order is:

1. Icon
2. Name
3. Device extensions
4. Device ID
5. Status
6. Network number
7. MAC address
8. Maximum APDU
9. Segmentation
10. Vendor name
11. Model name
12. Firmware revision
13. Application software version
14. Character set
15. Enabled
16. Health
17. Use COV
18. Maximum COV subscriptions
19. COV subscriptions

This is not merely a display list. The source assigns per-column types and flags: Name and Device ID/network/MAC are editable; Status and vendor/model/firmware/application version are read-only; APDU/segmentation/character set/Enabled/Health/COV limits and COV subscription count are hidden by default, with Enabled and COV controls still editable. Preserve the visibility and editability metadata rather than flattening every field into an always-visible grid.

Classic Workbench also has 19 columns, but its leading columns are Name, Type, Device Extensions (no HTML5 Icon column), and its final status ordering is Health before Enabled. The Rust contract keeps this separate Workbench ordering rather than pretending both Niagara views are identical.

The custom Device ID column and MAC column are separate model classes. Device ID editing is not just editing the visible label.

### Device discovery flow

Source: `BacnetDeviceUxManager.js` and bytecode for `BBacnetDiscoverDevicesJob`.

1. The manager resolves its containing `BacnetNetwork`, including when opened on a nested device folder.
2. It reads `bacnetComm/network/routerTable`, takes the router entries' DNET values and creates `DiscoveryNetworks`.
3. It presents `DeviceDiscoveryConfig` for the user to select discovery networks/ranges.
4. The default device-instance range is 0 through 4,194,302 (inclusive); default response wait is 10 seconds. A custom range uses inclusive low/high bounds. The manager sends Who-Is globally for all networks or to the selected DNETs.
5. Incoming I-Am responses are filtered by both device-instance range and selected network numbers. Niagara also determines the address/link-layer type from the network port (IP, Ethernet or MS/TP).
6. Duplicate detection first checks prior I-Am rows by device instance number only (not DNET, address or object type). The later row is retained and marked Duplicate. A final pass groups rows by exact Device Object Identifier and marks every member of an exact-identifier group as Duplicate. Thus an exact repeated identifier marks both rows; a same-instance/different-object-type collision marks the later row. No candidate is silently discarded.
7. For each I-Am response Niagara reads Object_Name (77), Object_List[0] (76), Services_Supported (97), Vendor_Name (121), Model_Name (70), Firmware_Revision (44), and Application_Software_Version (12). A bad/empty/invalid one-character Object_Name is rejected as a proposed name. The I-Am payload supplies the object identifier, max APDU, segmentation and vendor ID.
8. On completion it loads job slots, leases the mounted result briefly, and fills the Learn table from `DiscoveryDevice` children.
9. The standard Device Manager commands are extended with **Time Synchronize**, **Change Device ID**, and **Who-Has**.

The Device Learn proposal creates a `BacnetDevice` and carries across the discovered Object Identifier, MAC/address, network number, APDU length, segmentation, vendor/model, firmware/application versions, character set, and `Use COV`. APDU length is converted to BACnet Unsigned. `Use COV` comes from the device's `Services_Supported.subscribeCov` bit (bit index 5), not from an observed point subscription.

Device Learn matches every candidate row as matchable. Existing-device matching is by BACnet Device Object Identifier, not by device name or MAC string.

### Two Niagara Device Learn table variants

The HTML5 `BacnetDeviceLearnModel.js` has 15 columns: Icon, Name, Object ID, Network, MAC, Vendor Name, Model Name, Maximum APDU, Segmentation, Vendor ID, Object-list Size, Character Set, Firmware Revision, Application Software Version, Duplicate. The Duplicate column is last and hidden by default.

Classic Workbench `BacnetDeviceLearn.java` has 14 columns (no icon) and places Duplicate immediately after Address. These are two real Niagara views; AVIC must not confuse the different column counts/order.

## 4. Point Manager — exact HTML5 table contract

Source: `bacnet-ux.jar/rc/wb/mgr/model/BacnetPointManagerModel.js`.

The HTML5 manager has **19 columns**, in this exact order:

| # | Column | Component property/path | Niagara flags |
|---:|---|---|---|
| 1 | Icon | icon renderer | default |
| 2 | Path | path renderer | UNSEEN, READONLY |
| 3 | Name | name | EDITABLE |
| 4 | Type | type | EDITABLE, UNSEEN |
| 5 | Out | `out` | READONLY |
| 6 | Enabled | `proxyExt/enabled` | EDITABLE, UNSEEN |
| 7 | Object ID | `proxyExt/objectId` | EDITABLE |
| 8 | Property | `proxyExt/propertyId` | EDITABLE |
| 9 | Index | `proxyExt/propertyArrayIndex` | EDITABLE |
| 10 | Tuning policy | `proxyExt/tuningPolicyName` | EDITABLE, UNSEEN |
| 11 | Data type | `proxyExt/dataType` | EDITABLE, READONLY, UNSEEN |
| 12 | Read status | `proxyExt/readStatus` | EDITABLE, READONLY |
| 13 | Write status | `proxyExt/writeStatus` | EDITABLE, READONLY |
| 14 | Device facets | `proxyExt/deviceFacets` | EDITABLE, UNSEEN, READONLY |
| 15 | Facets | `facets` | EDITABLE, UNSEEN |
| 16 | Conversion | `proxyExt/conversion` | EDITABLE, UNSEEN |
| 17 | Read value | `proxyExt/readValue` | UNSEEN |
| 18 | Write value | `proxyExt/writeValue` | UNSEEN |
| 19 | Fault cause | `proxyExt/faultCause` | UNSEEN |

Classic Workbench `BBacnetPointManager` has the same 18 engineering columns without the HTML5 icon column. The Rust contract now records both variants and the HTML5 property paths/flags.

New-point creation is typed: Boolean, Numeric, Enum and String points receive the corresponding BACnet proxy extension. Boolean facets default to true/false text; Numeric facets default to null units, precision 1 and unbounded min/max; Enum facets use the default enum range. For a real BACnet proxy extension, the point's facets are copied into `deviceFacets`.

## 5. Point Learn — actual Niagara decision tree

Sources: `PointLearn.java` bytecode in `bacnet-wb.jar` and `BacnetPointUxManager.js` in `bacnet-ux.jar`.

### Property metadata lookup

The HTML5 manager loads the device slots first (including its enumeration list), then tries the device's vendor-specific `vendorObjectTypesFile`. If no vendor-specific entry exists, it uses the generic `objectTypes.xml` catalogue. The two Niagara clients deliberately differ at this point. Classic Workbench `PointLearn.toTypes()` derives the ASN tag from the actual `BDiscoveryPoint.value` type through `AsnUtil.getAsnType()` when `PropertyInfo` is absent. HTML5 `BacnetPointUxManager.getPropertyInfo()` instead constructs a `PropertyInfo` with `ASN_UNKNOWN_PROPRIETARY (-6)` when both catalogues miss the property; its type chooser therefore offers String Point/Writable. AVIC's HTML5 Learn must preserve the HTML5 behavior, while a future Workbench-compatibility path must not silently reuse it.

`PropertyInfo` carries property id/name, ASN type, declared Baja type, facet marker, facet-control policy, enum extensibility, bit-string metadata and array size. Enum metadata can provide an extensible range from the device's enumeration list.

### Candidate type selection

The classic Workbench bytecode and HTML5 manager agree on the important ordering:

- ASN Boolean: Boolean Point, Boolean Writable.
- ASN Unsigned or Integer: Enum Point, Enum Writable, then Boolean Point, Boolean Writable.
- ASN Real or Double: Numeric Point, Numeric Writable.
- ASN Enumerated: Enum Point/Writable; if declared type is `bacnet:BacnetBinaryPv`, Boolean Point/Writable is inserted first.
- ASN Array: HTML5 offers Numeric/Boolean/Enum candidates only for a positive element index. For the unindexed array parent (and index zero), HTML5 still appends String Point/Writable as its generic fallback; classic Workbench returns no candidates for an unindexed array. The indexed candidate order depends on the BACnet object type:
  - Analog Output / Analog Value: Numeric, Boolean, Enum (Writable before Point).
  - Binary Output / Binary Value: Boolean, Enum, Numeric (Writable before Point).
  - Multi-state Output / Multi-state Value: Enum, Numeric, Boolean (Writable before Point).
  - Other objects: Numeric, Boolean, Enum (Point before Writable).
- String Point and String Writable are appended after the scalar/array type candidates.
- NULL (ASN 0), constructed (ASN -1) and list (ASN -3) values do not produce a point candidate. Choice/Any values (ASN -4/-5), unsupported scalar tags, and unmapped/proprietary values fall through to String Point/Writable.

For scalar values, Niagara prefers Writable first only for Analog Output (object type 1), Binary Output (4) and Multi-state Output (14). Do not apply that scalar preference to all BACnet object types. ARRAY ordering has the additional Value-object cases listed above.

The Learn table is a tree, not a flat list. Root objects expose `hasChildren`; expanding a node calls the discovery job's `discover(discoveryPoint)` action to fetch its children. The UX derives icons from the property ASN type and uses the same vendor-specific-then-generic property metadata lookup.

The raw HTML5 models in `bacnet-ux.jar` confirm three separate result tables:

- `BacnetPointLearnModel.js`: seven columns — Icon, Object Name, Object ID, Property Identifier, Index, Value, Description. The icon is read from the discovery tree node's `$icon`, preserving the ASN-derived icon selected for that property.
- `BacnetDeviceLearnModel.js`: 15 columns — Icon, Name, Object ID, Network, MAC, Vendor Name, Model Name, Maximum APDU, Segmentation, Vendor ID, Object-list Size, Character Set, Firmware Revision, Application Software Version, Duplicate.
- `BacnetConfigLearnModel.js`: five columns — Icon, Object Name, Object ID, Value, Description.

These are Learn result models, not the editable Device/Point/Config Manager grids. Keep their column order and purpose separate.

### Existing-point identity

An existing point matches only when the component is a ControlPoint with a BACnet proxy extension and all of these are equal:

- BACnet object type and instance;
- property identifier tag;
- property array index (no index is represented as -1 in Niagara's UX comparison).

Name is not an identity key. AVIC should safely return false for a non-BACnet proxy extension rather than reproducing a possible Java cast exception.

### Proposed point row

Niagara proposes the name from Object_Name, or the Object Identifier string when Object_Name is empty. For a property other than Present_Value (property id 85), it appends `-propertyIdentifier`; for an array element it appends `_index`; it changes `/` to `.` and escapes the slot path.

The proposal also sets Object ID, Property ID, optional array index, Data Type when metadata exists, Read Status = `unsubscribed`, and Write Status = `readonly` or `writable` according to the chosen control point type.

The HTML5 UX proposal name is intentionally different from the classic Workbench row builder: it uses Object_Name (or the Object Identifier string), appends `-propertyIdentifier` except for Present_Value, appends `_index` for an indexed array element, then replaces `/` with `.`. It does not call `SlotPath.escape` in this proposal function. HTML5 Device Learn likewise proposes the discovered `deviceName` verbatim; classic Workbench uses `SlotPath.escape`. AVIC keeps these view-specific rules separate.

A newly created writable point is disabled when it targets an output object (Analog Output, Binary Output, Multi-state Output), or when it targets an Analog Value, Binary Value or Multi-state Value that actually has a Priority_Array. For value objects, Niagara calls the discovery job's `checkForPriorityArray`; it does not guess from the object type.

### Facets and conversion

The manager first uses facets already present on the discovery row; if absent, it invokes `discoverFacets(objectId)`. For enum properties it resolves the declared enum range, using the device's extensible enumeration list when the property metadata says the enum is extensible.

Facet-control policy is meaningful:
- `all`: copy all discovered facets;
- `units`: copy only units;
- `no`: do not import discovered facets;
- otherwise: use discovered facets when non-empty, retaining the point's defaults when empty.

Niagara writes the selected facets to `deviceFacets`, then removes the prioritized-present-value (`priPV`) facet from the ControlPoint facets. Preserve the distinction between device facets and point facets.

## 6. Discovery job and transport behavior

Relevant runtime classes include `BBacnetDiscoverJob`, `BBacnetDiscoverDevicesJob`, and `BBacnetDiscoverPointsJob`.

- Base discovery reads the device's BACnet Object_List. Failure to read Object_List fails the discovery job; it is not reported as an empty successful scan.
- Point discovery is lazy: root object discovery and expanded child discovery are separate actions.
- When ReadPropertyMultiple is advertised, Niagara uses RPM for property discovery. If RPM is unsupported, returns no result, or raises a BACnet exception, it falls back to the device's required-property list and individual reads.
- If the RPM result reports an error for a property, Niagara retains a discovery row with an error value rather than silently dropping the property.
- A property row uses vendor/generic PropertyInfo to decode the returned ASN value. If metadata is unavailable, Niagara takes a generic decode path.
- Array/list child values are expanded by reading their indexed elements. A failed element read is retained with a `???` value and logged, rather than aborting all siblings.
- Facet discovery and Priority_Array checks are explicit job actions and may require additional device reads.

This is why Learn transport strategy is page/request-local. A change in RPM strategy between pages is not a device-wide inconsistency and must not abort the overall Learn.

## 7. BACnet proxy extension runtime contract

The HTML5 `BacnetProxyExt.js` also overrides `getFacets(slot)`: when mounted beneath a `BacnetDevice`, `objectId` uses that device's `enumerationList.objectTypeFacets`, and `propertyId` uses `enumerationList.propertyIdFacets`. For an unmounted extension, a missing containing device, or any other slot, it delegates to the ordinary Driver `ProxyExt` facet behavior. This is separate from the per-property enum range selection during Learn: non-extensible enum properties use the declared type's range; extensible enum properties use `device.enumerationList.getEnumRange(propertyInfo.getType())`.

`BBacnetProxyExt` in `bacnet-rt.jar` exposes engineering properties:

- `deviceFacets`, `objectId`, `propertyId`, `propertyArrayIndex`, `dataType`;
- `readStatus`, `writeStatus`;
- actions `forceRead`, `forceWrite`, `subscribeCov`, and `ackAlarm`.

It also implements poll/COV lifecycle, subscribed/unsubscribed read paths, write handling, read/write failure reporting, status-flag handling, priority-array detection and prioritized-present-value behavior. AVIC must model these as runtime semantics, not just columns in the manager.

COV is not selected by the point's Use COV flag alone. Niagara requires all four conditions: tuning-policy Use COV enabled, device `canAddCov()`, object type supports COV on that device, and Property ID = Present_Value (85). If any condition fails, the point stays on the poll service. On an eligible point, Niagara queues SubscribeCOV and immediately forces a read.

The subscription state machine is 0 Unsubscribed, 1 Polled, 2 COV, 3 COV Pending, 4 Polled After COV Failure, 5 COV Renewal Pending. A duplicate request in state 3 is suppressed; state 4 retries SubscribeCOV; state 5 retries renewal. A failed subscription falls back to polling and schedules retry after 10 seconds. A successful subscription schedules renewal at half the configured lifetime, with a five-minute minimum; a non-positive lifetime uses Niagara's 24-hour default. Disabling COV while active unsubscribes from COV, clears cached poll-list entries and cancels the resubscribe ticket.

## 8. Runtime utility types and diagnostics

`bacnetUtil-rt.jar` declares:

- device/service/APDU-size/Services-Supported/RPM/segmentation overrides;
- `PeriodicNumericPoint` and `PooledWorkerPoint`;
- received/sent bytes, received/sent messages, average latency and MS/TP token metrics;
- forwarding wiretap and forwarded-message sink.

These are operational controls/observability. The per-device overrides must feed capability planning and Learn transport selection; metrics should be tied to the actual BACnet worker/runtime, not fabricated UI values.

## 9. AVIC implementation boundary

The archive is a behavioral/type/manager specification. Do not port Niagara Java line-by-line. Implement native AVIC behavior with this ownership:

- C BACnet worker: BACnet protocol encoding/decoding and network I/O only.
- Rust Supervisor: worker lifecycle, generation fencing, capability negotiation and restart/health.
- Rust engineering/runtime: canonical device/point/property models, metadata catalogue, discovery jobs, Learn candidate selection, existing matching, facets, priority array checks, read/write/COV state, history/schedule import orchestration.
- HTML5: contextual managers, tree Learn table, columns, dialogs, commands and row editors bound to Rust APIs.

The current Rust parity module is the first implementation slice. The next code slices are: full object/property metadata ingestion (including vendor XML), device discovery configuration and row proposals, lazy point-tree expansion/facets, proxy runtime status/write semantics, then schedule/history managers and the separate AWS/OWS branches.


## 10. Config Manager — discovered BACnet objects

Sources: `BacnetConfigUxManager.js`, `BacnetConfigLearnModel.js`, `BacnetConfigMgrModel.js`, and `BBacnetConfigManager$Learn` bytecode.

- Config Manager is attached to `BacnetConfigDeviceExt` and `BacnetConfigFolder`; it is not a global page.
- The HTML5 manager has 9 columns including Icon; classic Workbench has 8 data columns. Config Learn has 5 HTML5 columns including Icon and 4 Workbench columns: Name, Object ID, Value, Description.
- The manager's main table creates concrete BACnet object types from the device extension's semicolon-delimited `configTypes`, preserving order but excluding `bacnet:BacnetDeviceObject`. New instances are BACnetObject components.
- Config discovery runs `BacnetDiscoverConfigJob`; the result is a flat list of `DiscoveryConfig` rows (no child expansion).
- Each `DiscoveryConfig.typeSpecs` is a semicolon-delimited list of candidate Baja types. Learn parses the list and presents those exact type choices in order.
- Existing-object matching requires a BACnetObject (or subtype) and exact BACnet Object Identifier equality. Object name is not an identity key.
- The proposed station name is Object_Name escaped as a Niagara SlotPath; Object ID is copied to the manager row.

## 11. Schedule Import / Export

Sources: `BBacnetDiscoverSchedulesJob`, `BBacnetScheduleDeviceExt`, `BBacnetScheduleImportExt`, `BBacnetScheduleExport`, and the Workbench manager/Learn classes.

### Schedule discovery and Learn

- Schedule discovery includes only BACnet Schedule (object type 17) and Calendar (object type 6). Calendar discovery reads Description only.
- Schedule discovery for protocol revision below 4 reads Present_Value (85), List_of_Object_Property_References (54), and Description (28). Revision 4+ prepends Schedule_Default (174).
- Type inference probes Schedule_Default first when supported, then Present_Value, then schedule content. The schedule content probe reads Weekly_Schedule indices 1–7 and Exception_Schedule index 0 for count followed by indices 1..N.
- Learn rows contain Name, Object ID, Schedule Type, Data Type and Description. Calendar objects get a calendar icon; Schedule objects get a schedule icon.
- Import Learn matches an existing schedule only when its BACnet schedule import extension has the same Object Identifier. Candidate schedule types must be legal subtypes of the discovered schedule type.
- A Calendar discovery row proposes the exact CalendarSchedule type. If the schedule Data Type is unknown/empty, Niagara offers Boolean, Numeric, Enum and String schedule types; otherwise it offers the discovered schedule type.
- Export Learn matches by Object Identifier. With no existing Supervisor ID it is matchable; otherwise a CalendarSchedule only matches BACnet Calendar (type 6), and other exportable schedules only match BACnet Schedule (type 17).
- Export Learn creates a BACnet Schedule Export component and fills Object ID and Data Type. The export manager adds **Use Device Schedule**, **Use Niagara Schedule**, and **Change Type** controls.

### Schedule component behavior

- Schedule Device Extension: `submitScheduleDiscoveryJob`, `skipWriteOnError`, schedule support version, remote read/write, Calendar references, and import/export creation.
- Schedule Import Extension: `supervisorId`, `objectId`, `priorityForWriting`.
- Schedule Export: `supervisorOrd`, `objectId`, `dataType`, `priorityForWriting`, `skipWrites`, `writeEnumAs`, `outOfService`; actions `readFromDevice`, `readChangeTypeParams`, `changeType`.
- Niagara writes Schedule_Default only when supported (protocol revision 4+) and configured; Weekly_Schedule can be written as one array or indices 1–7; Exception_Schedule can be written as one array or index 0 followed by indices 1..N. Calendar writes Date_List.
- Effective_Period and Priority_For_Writing are separate optional writes. Skip-write profiles are data-type-specific; they must not be collapsed into one generic skip flag.
- Composite schedule calendar references are resolved/imported. Special events are sorted by priority and priorities are assigned by order before write. Preserve the device-side skip-write-on-error behavior.

## 12. Trend Log / History Import

Sources: `BBacnetDiscoverTrendLogsJob`, `BBacnetHistoryDeviceExt`, `BBacnetHistoryImportManager`, `BBacnetHistoryImport`, and `BAbstractBacnetHistory`.

### Trend Log discovery

- Discovery includes TrendLog (object type 20) and TrendLogMultiple (object type 27) only.
- It reads Log_DeviceObject_Property (132) and Description (28).
- Direct type inference uses the referenced object/property when the reference is concrete and points at Present_Value (85):
  - Analog Input/Output/Value (object types 0–2) → Numeric.
  - Binary Input/Output/Value (3–5) → Boolean.
  - Multi-state Input/Output/Value (13, 14, 19) → Enum.
- A wildcard referenced object instance (4,194,303) is not a concrete target. If direct inference fails, Niagara inspects actual log-record value types; if that does not resolve, it uses referenced PropertyInfo ASN metadata. Unknown referenced properties fall back to String; a row without usable evidence remains Unknown.
- TrendLog Learn columns are Name, Object ID, Type and Description. Every discovered row is matchable; existing matching uses exact BACnet Object Identifier.
- Object type 27 creates TrendLogMultiple import; other discovered logs create standard BACnet History Import. The default type is standard History Import, while the device extension can expose a dynamic semicolon-delimited list of import types.

### History import configuration and ReadRange

The History Import model extends the standard import columns with Object ID, Time Zone, Local History Name Format, Local History Name, discovered history type and Always By Time. Time Zone defaults to Niagara's default zone; the history device extension resolves the device timezone.

Import requires an operational device and ReadRange service support. Unsupported ReadRange is an import error; this path does not silently replace ReadRange with polling.

- BACnet property: Log_Buffer (131).
- Initial page size: 10 records when no explicit value is configured.
- Protocol revision below 3 starts with Niagara's legacy range selector value 4.
- Revision 3+ starts by sequence number (selector value 6), after reading Total_Record_Count (145) and Record_Count (141) to find the oldest retained sequence and skip overwritten ring-buffer records.
- Always By Time uses selector value 7.
- RejectException reason 6 switches any current range mode to selector value 7. The source bytecode does not restrict this fallback to sequence mode.
- Pages advance from the first sequence number; a missing first sequence is derived from the last processed sequence. Sequence numbers wrap at the BACnet trend-log maximum.
- Niagara detects repeated identical ReadRange responses to prevent an infinite loop. Empty/no-item responses terminate the page loop.
- Each BACnet log record is converted to a Niagara history record and appended to the local history database. A malformed individual record is logged and skipped without discarding valid siblings.
- Record timestamps are corrected from the timestamp's timezone offset to the device timezone offset before append.

## 13. Other BACnet Workbench managers

The archive also contains managers beyond Device, Point, Config, Schedule and History:

- `BBacnetExportManager`: BACnet server-side export table for local station objects, with target name, object name/type, instance number, target output, export ORD, export status, fault cause, description and writable-slot metadata.
- `BBacnetFileExportManager`: file export view over the same export framework.
- `BBacnetNiagaraLogExportManager`: Niagara history/log export view, including history identity and log type.
- `BBdtManager` and `BFdtManager`: BACnet/IP Broadcast Distribution Table and Foreign Device Table management, with New/Edit/Delete operations.
- AWS and OWS have separate manager/type families and migration code. They should remain separate AVIC capability modules, not be folded into BACnet/IP device Learn.

These are extracted manager families, not a claim that all their AVIC implementations are complete. Each needs its own behavior contract and evidence-backed readiness row.
