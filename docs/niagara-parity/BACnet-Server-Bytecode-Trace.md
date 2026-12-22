# Niagara BACnet Server — bytecode trace (4.7.110.26)

Source: `niagara.zip`, nested modules `bacnet-rt.jar` (4.7.110.26) and
`bacnet-wb.jar` (4.7.110.26). This note records signatures and control-flow
entry points read from the archived class files with `javap -p`. It is
behavioral evidence, not copied Java source and not a claim that AVIC already
implements every path.

## 1. Runtime server layer

Archived class: `com.tridium.bacnet.stack.server.BBacnetServerLayer`.

The class implements both `BacnetConfirmedServiceChoice` and
`BacnetUnconfirmedServiceChoice`. Its owned handler roles are distinct:

- `DeviceHandler`
- `PropertyHandler`
- `FileHandler`
- `CovHandler`
- `TimeSyncHandler`
- `PrivateTransferHandler`

The public dispatch boundary includes:

- `started()` and `stackStopped()`
- `receiveConfirmedRequest(address, invokeId, request, networkPriority)`
- `receiveUnconfirmedRequest(address, request, networkPriority)`
- `process(ServerRequest)`
- `processUnconfirmedRequest(ServerRequest)`
- `processConfirmedRequest(ServerRequest)`
- service-listener registration/unregistration for BACnet services, private
  transfers, I-Am and I-Have.

**Porting consequence:** a server listener is not just a socket plus a generic
property callback. Confirmed and unconfirmed services enter a common server
layer, then route to service-specific handlers. AVIC must preserve this
separation: C owns BACnet APDU/address/transport encoding; Rust owns Station
identity, policy, durable state and command admission.

## 2. Export table identity and indexing

Archived class: `com.tridium.bacnet.stack.server.BBacnetExportTable`.

The implementation maintains four distinct indexes/collections:

- `exportsByObjectId`
- `exportsByObjectName`
- `objectList`
- `objectIdsByOrd`

Its public operations include `export`, `exportByOrd`, `unexport`,
`byObjectId`, `byObjectName`, `byObjectOrd`, `writeObjectIds`,
`getObjectIds`, `getEntry(index)`, `getSize`,
`getExportedObjects(type)`, and next-instance allocation.

It also exposes a comparator for server-object ordering and a maintenance
operation `reorderOutOfServiceExt`.

**Porting consequence:** Object_Identifier, Object_Name, Station component
ORD, and Object_List order are separate lookup concerns. A single map keyed
only by object ID is not a faithful export registry. AVIC's Rust registries
must keep these identities mutually consistent under atomic create/delete,
and Object_List array index 0 / one-based element reads must reflect the
same committed snapshot.

## 3. Export Folder is itself an exported BACnet object

Archived class: `com.tridium.bacnet.stack.server.BBacnetExportFolder`.

It implements `BIBacnetExportObject` and
`BacnetPropertyListProvider`, and extends a Niagara folder. Its exposed
properties include Status, Fault_Cause, Object_Identifier, Object_Name,
Description, Node_Type, Node_Subtype and Subordinates.

The class has explicit lifecycle/configuration hooks:
`started`, `stopped`, `changed`, `setObjectOrd`,
`checkConfiguration`, `isFatalFault`, and
`checkFatalFault`. It tracks old Object_Identifier/Object_Name and a
duplicate flag.

Its BACnet surface includes:

- `readProperty`
- `readPropertyMultiple`
- `readRange`
- `writeProperty`
- `addListElements` / `removeListElements`
- subordinate add/modify/remove
- subordinate-list and subordinate-annotation reads
- `getPropertyList`

**Porting consequence:** Export Folder is not only a UI grouping node. It has a
wire-visible object identity and subordinate-list behavior. AVIC must keep
folder lifecycle, parent/child hierarchy, duplicate detection, and BACnet
property projection in one Rust-owned transaction.

## 4. Export-object interface and writable point descriptor

Archived interface: `javax.baja.bacnet.export.BIBacnetExportObject`.

The common export contract requires parent/component/ORD access, status,
fatal-fault and configuration checks, Object_Identifier/Object_Name, property
list, ReadProperty, ReadPropertyMultiple, ReadRange, WriteProperty, and
list-element mutation. It also has transport-layer attachment and dynamic
creation semantics.

Archived point descriptor:
`javax.baja.bacnet.export.BBacnetPointDescriptor`.

The descriptor carries point ORD, Object_Identifier, Object_Name, Reliability,
Out_Of_Service, Description and Notify_Type. It exposes explicit COV actions
(add/remove subscription, send notification, check COV) and writable-slot
configuration (`makeWritable`). Its runtime methods include configuration
validation, status/reliability updates, event-state/acknowledged-transition
metadata, event-enable and event-priority metadata, Notification Class lookup,
COV subscription lookup/expiry, current COV value access, and BACnet
ReadProperty/ReadPropertyMultiple/ReadRange/WriteProperty.

**Porting consequence:** point export combines a stable Station point binding,
configuration validity, Out_Of_Service/reliability state, commandability and
COV source behavior. These must not be collapsed into a bare Present_Value
field or a transport-owned cache.

## 5. Dynamic object creation/deletion is a separate handler

Archived class: `com.tridium.bacnet.stack.server.object.BObjectHandler`.

The class implements the confirmed-service handler contract and exposes
`createEnabled` and `deleteEnabled`. The built-in Creator and Deletor
registries are not generic point factories. The `addObjectCreator(int)`
and `addObjectDeletor(int)` bytecode tables register exactly:

| BACnet Object Type | Creator | Deletor |
|---:|---|---|
| 6 — Calendar | `BCalendarCreator` | `BCalendarDeletor` |
| 9 — Event Enrollment | `BEventEnrollmentCreator` | `BEventEnrollmentDeletor` |
| 15 — Notification Class | `BNotificationClassCreator` | `BNotificationClassDeletor` |
| 17 — Schedule | `BScheduleCreator` | `BScheduleDeletor` |
| 20 — Trend Log | `BTrendLogCreator` | `BTrendLogDeletor` |

No built-in dynamic Creator/Deletor is registered by this handler for
Analog/Binary/Multi-state point types, File (10), TrendLogMultiple (27), or
Device (8). Point objects are exported by the point/export manager path.
TrendLogMultiple being present in the protocol type inventory does not make
it dynamically creatable through this handler.

### CreateObject control flow observed in `processCreateObjectRequest`

1. Read the object type and optional Object Identifier from the decoded
   request. If the object type is omitted, derive it from Object Identifier;
   if both are absent, return Object / Value_Out_Of_Range.
2. Check the BACnet Object Type inventory. Unknown types return
   Object / Unsupported_Object_Type.
3. Check `createEnabled`. If false, return
   Object / Dynamic_Creation_Not_Supported.
4. Ensure the `dynamicObjects` folder exists under the canonical export table.
5. Call `checkForObjectSpace(objectType)`; failure returns
   Object / No_Space_For_Object.
6. If the request did not supply an Object Identifier, obtain the next
   identifier for that object type from the descriptor utility.
7. Resolve a type-specific Creator. Existing child Creator components are
   checked first; otherwise the built-in type switch lazily adds one of the
   five Creator types above. No Creator returns
   Object / Dynamic_Creation_Not_Supported.
8. Check the complete export table for duplicate Object Identifier. A
   duplicate returns Object / Object_Identifier_Already_Exists.
9. Call the Creator to construct its typed export object. Schedule has a
   special creation overload that receives the complete initial-value list,
   because schedule type is inferred from schedule-related values.
10. Validate and apply each initial property value through the Creator's
    `isInitialValueSupported`, `checkProperties` and
    `writeInitialValue` contract. The Creator's supported-initial-property
    list is narrower than its ordinary writable/readable property list.
11. If an initial property is unsupported or its write fails, call the
    matching type Deletor to roll back the partially created object, then
    return the corresponding property error. ASN.1 failures map to
    Property / Invalid_Data_Type; BACnet failures map to
    Property / Inconsistent_Parameters. The handler does not ACK a partial
    object.
12. Call Creator `postProcess`, then return CreateObjectAck with the
    committed Object Identifier.

The Creator base class additionally defines `exportObject`,
`getSupportedInitialValue`, `getSupportedProperty`, `shouldExport` and
`postProcess`. These are type-specific contracts, not optional generic
metadata.

### DeleteObject control flow observed in `processDeleteObjectRequest`

1. Check `deleteEnabled`. If false, return Object /
   Dynamic_Creation_Not_Supported.
2. Reject Device Object type 8. Device identity is not a dynamic object and
   must never be deleted through this service.
3. Confirm that Object Identifier exists in the canonical export table.
   Missing object returns Object / Unknown_Object.
4. Resolve the matching type-specific Deletor, checking configured child
   Deletors before lazily adding the built-in Deletor. No Deletor returns
   Object / Dynamic_Creation_Not_Supported.
5. Run Deletor `deleteObject`. It may reject based on type-specific
   dependencies or an associated remote extension; any error is returned
   unchanged as BACnet Error.
6. Return DeleteObjectAck only after successful Deletor completion.

**Porting consequence:** a generic point descriptor constructor is not a
faithful implementation of Niagara CreateObject. AVIC must use an explicit
Creator registry, parse the service's initial-property sequence, call the
matching typed Creator, and roll back through the matching Deletor on any
failure. Deletion must preserve typed dependency checks.

## 6. Required AVIC request/commit sequence

The Niagara class boundaries above imply the following AVIC sequence:

1. C Server Layer receives a confirmed/unconfirmed APDU and validates its
   transport envelope, invoke ID, service choice and source address.
2. C decodes only the service-specific BACnet fields and submits a bounded,
   correlated RPC to the owning Rust Station Runtime.
3. Rust resolves the exact Station, active Worker binding, generation/epoch
   and authenticated peer; no BACnet payload field is accepted as a principal.
4. Rust resolves the object from the committed export registry and applies
   the service-specific rules (read, write, create/delete, file, COV, history).
5. Mutations pass the relevant authority/lease/priority checks and durable
   model + audit transaction. Point commands additionally dispatch to the
   distinct owning device Worker and require correlated ACK plus independent
   readback; server-side model mutation alone is not a physical write.
6. Rust returns a typed result correlated to RPC ID, invoke ID, service,
   generation and Worker epoch.
7. C encodes the exact BACnet ACK/Error/Reject/Abort and sends it to the
   original source. No success ACK is sent before Rust reports committed
   success.

## 7. AVIC implementation boundary and next code slice

The consolidated AVIC line already contains Rust export registries, Device
Object/Object_List projection, point and auxiliary descriptor families,
priority arbitration, Rust ReadProperty/ReadPropertyMultiple resolution,
server RPC dispatch, C server APDU handlers, and COV/File/ReadRange service
slices. The exact current PR head and CI must be checked independently; this
document does not upgrade feature status.

The first Rust lifecycle slice is now implemented in
`rust/avic-engineering-core/src/bacnet_server_object_lifecycle.rs` and
exported from Engineering Core:

- explicit `create_enabled` / `delete_enabled` gates default to false;
- type-specific point creators cover the Niagara point export families
  (Analog, Binary, Multi-state, Character String, Integer and Positive Integer);
- default Present_Value types are selected by object type and validated by
  the canonical descriptor constructor;
- automatic instance allocation uses the canonical Object_List projection,
  including other export tables, and selects the lowest free instance;
- create validates Object_Identifier/type agreement, duplicate IDs and names,
  point binding, folder membership and the complete cross-table Station model
  before swapping the candidate model;
- delete requires an exact trusted Station/point/generation binding and cannot
  remove an object after the Station binding has changed;
- unit tests cover disabled gates, defaults, mismatched type, duplicate
  identity/name, lowest-gap allocation and stale-generation deletion.

This is the canonical Rust lifecycle primitive, not yet a complete BACnet
CreateObject/DeleteObject service. Remaining work:

- C confirmed-service decode/encode and APDU registration for CreateObject and
  DeleteObject using the pinned BACnet Stack codec;
- Rust RPC service enum/decoder and Station-owner dispatch to this exact
  lifecycle module;
- trusted peer/object lifecycle authorization plus durable model/audit commit
  before returning a successful BACnet ACK;
- type-specific auxiliary-object creators/deletors (Calendar, Schedule,
  TrendLog, NotificationClass, EventEnrollment and File), with dependency
  checks such as NotificationClass-in-use;
- BACnet simulator interoperability and restart/readback tests.

Until those wire, authority, durability and simulator steps pass, AVIC must
not advertise CreateObject/DeleteObject server support as complete.
