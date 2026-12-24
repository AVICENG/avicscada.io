# BACnet Server CreateObject / DeleteObject — Niagara bytecode trace

Reference archive: `niagara_2.zip`, `bacnet-rt.jar`, Niagara 4.7.110.26 bytecode.
Inspection method: `jar tf`, `javap -p`, and `javap -p -c`. This is a behavioral trace, not copied Java source.

## Exact Niagara dispatch order

The confirmed-service path is:

1. `BBacnetServerLayer.receiveConfirmedRequest` queues the request; `processConfirmedRequest` dispatches the service to its configured handler.
2. `BObjectHandler.receiveRequest` routes confirmed service choice  createObject / deleteObject to separate request processors.
3. Create and delete have independent `createEnabled` and `deleteEnabled` gates. Both are false by default in the class initializer.
4. The handler returns a BACnet service primitive: ACK, Error, or Reject. The server layer owns confirmed-service response delivery and invoke-ID correlation.

## CreateObject — observed bytecode sequence

Class: `com.tridium.bacnet.stack.server.object.BObjectHandler`.

`processCreateObjectRequest(address, request)` performs the following in order:

1. Read `objectType` and optional `objectId`. If the request uses the unspecified type sentinel, derive the type from `objectId`; if neither is supplied, return Object / Value_Out_Of_Range.
2. Ask `ObjectTypeList.isObjectTypeKnown(type)`. Unknown type returns Object / Unsupported_Object_Type. This check occurs **before** the create-enabled gate.
3. Check `createEnabled`. If false, return Object / Dynamic_Creation_Not_Supported.
4. Ensure the export table has the `dynamicObjects` folder, creating a `BFolder` when absent.
5. Call `checkForObjectSpace(type)`. In this archive's bytecode this method currently returns true unconditionally; do not infer a real license/quota check from its name.
6. If no Object Identifier was supplied, allocate one through `BacnetDescriptorUtil.nextObjectIdentifier(type)`.
7. Resolve a type-specific Creator. A missing Creator returns Dynamic_Creation_Not_Supported. A supplied Object Identifier already present in the export table returns Object / Object_Identifier_Already_Exists.
8. Enter `createObject(creator, objectId, initialValues)`. Instance numbers above 4,194,302 are rejected (Reject reason 80).
9. Construct the typed object through the Creator. Schedule (type 17) has a special overload that receives the initial-value list to infer its concrete schedule type. Creator construction exceptions become Reject reason 7.
10. Call `creator.exportObject(exportTable, object)` before applying initial properties. A returned ErrorType is returned to the client.
11. Iterate initial properties in request order. For each property:
    - `creator.checkProperties(propertyId)` must pass; otherwise delete the newly exported object and return Property / Unknown_Property with the 1-based list index.
    - `creator.isInitialValueSupported(propertyId)` must pass; otherwise delete the object and return Property / Write_Access_Denied with the 1-based list index.
    - Call `creator.writeInitialValue(object, propertyValue)`. ASN/type errors map to Property / Invalid_Data_Type; BACnet errors map to Property / Inconsistent_Parameters; creator ErrorType is returned. Each failure attempts deletion of the partially created object before responding.
12. Only after every initial value succeeds, call `creator.postProcess(object)` and return CreateObject ACK with the allocated/supplied Object Identifier.

Important: the request's initial values are not arbitrary property writes. They are filtered by two Creator-specific property sets (supported properties and supported initial values), then decoded/written by the concrete Creator. A generic point descriptor is not a valid fallback.

## Built-in Creator registry

The bytecode in `BObjectHandler.addObjectCreator(int)` lazily registers exactly these built-ins:

| Object type | BACnet object | Creator |
|---:|---|---|
| 6 | Calendar | `BCalendarCreator` |
| 9 | Event Enrollment | `BEventEnrollmentCreator` |
| 15 | Notification Class | `BNotificationClassCreator` |
| 17 | Schedule | `BScheduleCreator` |
| 20 | Trend Log | `BTrendLogCreator` |

No built-in CreateObject Creator is registered there for Device (8), File (10), point types, TrendLogMultiple (27), or arbitrary standard object types. A custom child Creator can be discovered by `getChildren(BBacnetObjectCreator.class)`; the handler uses a matching child before attempting the built-in registration.

## DeleteObject — observed bytecode sequence

`processDeleteObjectRequest(address, request)`:

1. If `deleteEnabled` is false **or** the requested Object Identifier is Device Object type 8, return Object / Object_Deletion_Not_Permitted. The bytecode constructs ErrorType class 1, code 23, whose Niagara enum value is `objectDeletionNotPermitted`. Device Object is therefore protected independently of the Deletor registry.
2. Confirm the Object Identifier exists in the export table. Missing object returns ErrorType class 1, code 31.
3. Resolve a type-specific Deletor. If none exists, return Object / Object_Deletion_Not_Permitted (ErrorType class 1, code 23).
4. Call `deletor.deleteObject(objectId, exportTable)`. Its ErrorType is returned without an ACK.
5. Return DeleteObject ACK only when the Deletor returns no error.

Built-in Deletors are registered for the same five types: Calendar (6), Event Enrollment (9), Notification Class (15), Schedule (17), and Trend Log (20). The abstract Deletor also checks whether the exported object is deletable; concrete Deletors may remove a remote extension or enforce dependencies. Deletion is not equivalent to blindly removing an Object_List row.

## AVIC implementation mapping and current boundary

- Rust `BacnetObjectCreatorKind` / `BacnetObjectDeletorKind` mirror the five built-in registrations.
- Rust lifecycle gates default to disabled. The Device Object is explicitly non-deletable.
- Rust deletion routes to typed Calendar, EventEnrollment, NotificationClass, Schedule and TrendLog table operations, validates a cloned candidate model, then swaps the candidate atomically.
- Object instance allocation reads the canonical `Object_List` projection and selects the lowest free instance of the requested type.
- The Rust CreateObject path now decodes Calendar (6) `Object_Name`, `Description`, and `Date_List` (Date, DateRange, WeekNDay choices), plus NotificationClass (15) `Object_Name`, `Description`, `Priority`, and `Ack_Required`. The per-Creator property matrices are checked before decoding. EventEnrollment (9), Schedule (17), and TrendLog (20) still lack typed initial-value decoders. Dynamic component creation/export and the complete production C APDU → authenticated Rust RPC → Station transaction → BACnet ACK path remain incomplete. Do not enable the wire service by merely calling `resolve_creator`.
- Point objects remain owned by Niagara-style Device/Point Manager workflows, not the built-in CreateObject Creator registry.

## Required AVIC transaction contract before enabling wire Create/Delete

`C APDU decode → authenticated WorkerSupervisor message (peer, generation, lease epoch, invoke ID, request) → Rust Station authorization and Creator/Deletor resolution → typed candidate construction → initial-value validation and dependency checks → durable model + audit commit → Object_List/export projection refresh → correlated C response`.

Failure before durable commit must leave the canonical Station model unchanged and return the mapped BACnet Error/Reject. The C Worker must not create or delete Station objects locally. No success ACK may be sent before the Rust owner confirms the committed result. Delete must preserve Device Object protection and type-specific Deletor checks. The same Rust operation must back manager/UI commands so there is only one lifecycle path.

## Source classes inspected

- `com.tridium.bacnet.stack.server.BBacnetServerLayer`
- `com.tridium.bacnet.stack.server.object.BObjectHandler`
- `com.tridium.bacnet.stack.server.object.BBacnetObjectCreator`
- `com.tridium.bacnet.stack.server.object.BBacnetObjectDeletor`
- `BCalendarCreator`, `BEventEnrollmentCreator`, `BNotificationClassCreator`, `BScheduleCreator`, `BTrendLogCreator`
- `BCalendarDeletor`, `BEventEnrollmentDeletor`, `BNotificationClassDeletor`, `BScheduleDeletor`, `BTrendLogDeletor`
- `BBacnetExportTable`, `BBacnetExportFolder`
