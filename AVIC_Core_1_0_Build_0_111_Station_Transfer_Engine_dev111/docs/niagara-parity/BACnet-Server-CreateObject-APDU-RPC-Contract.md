# BACnet Server CreateObject APDU → Station RPC Contract

## Scope

This document records the integrated wire-to-Station bridge and the currently wired typed Creator subset for BACnet confirmed CreateObject on the single BACnet integration branch. It distinguishes implemented Station behavior from Niagara Creator registrations that are not yet composed into the production transactional adapter.

## C Worker responsibilities

The pinned BACnet Stack revision is `45f9831996f1a17504a790da91a4113f2974595c`.

- Register `SERVICE_CONFIRMED_CREATE_OBJECT` in the active C Worker object-service module.
- Reject segmented requests because this service handler does not implement segmented APDU assembly.
- Decode the request with `create_object_decode_service_request`.
- Decode each `BACnetPropertyValue` in the stack-owned decoded initial-value buffer with `create_object_decode_initial_value`.
- Forward object type, optional requested instance, and each initial property's property id, optional array index, optional priority, and exact application-value octets (hex encoded) to the Rust Station RPC.
- Encode a success response only from the Rust-correlated result using `create_object_ack_encode`; encode BACnet Error/Reject/Abort outcomes without substituting a SimpleACK.
- Encode the CreateObject-specific Error payload with `create_object_error_ack_encode`, including the one-based `first_failed_element_number` (zero for request/model failures).

The C Worker does not choose Station component identities, create engineering components, assign trusted bindings, or claim authorization.

## Rust Station responsibilities

The RPC service is `create_object`. The dispatcher:

1. Validates the request envelope, Station generation, Worker epoch and trusted ingress binding.
2. Resolves the BACnet peer to a configured Station principal and authorizes the peer.
3. Enforces the Station CreateObject policy and Niagara built-in Creator registry (Calendar 6, EventEnrollment 9, NotificationClass 15, Schedule 17, TrendLog 20).
4. Requires an explicit object-create authorization callback.
5. Applies Niagara Creator ordering: validate supported type and policy, allocate/validate Object Identifier, validate the ordered initial-property allow-list, then decode values and build a typed Station plan.
6. Rejects duplicate initial-value targets while allowing distinct array elements; malformed constructed/context-tag values and unsupported property combinations fail with the original one-based initial-value index.
7. For the built-in transactional Station-store adapter, resolves trusted component identity from the allocated object id and ingress Station generation. It currently composes:
   - **Calendar (6):** Object_Name, Description and typed Date_List entries.
   - **NotificationClass (15):** Object_Name, Description, Notification_Priority and Ack_Required.
8. Validates the typed plan against the candidate BACnet Station model and requires a durable model + lifecycle-audit commit before swapping the live model.
9. Returns the created Object Identifier only after the durable commit, for correlated ComplexACK encoding.

No principal, permission, binding, component identity, lease or generation is accepted from the BACnet APDU payload.

## Fail-closed behavior and remaining work

- If policy, authorization, typed Creator, or durable commit requirements are absent, the dispatcher returns an error/Abort. It never fabricates a successful CreateObject ACK.
- The transactional Station-store adapter currently wires Calendar and NotificationClass only. EventEnrollment (9), Schedule (17) and TrendLog (20) are registered in the Niagara-derived lifecycle model but are not yet composed into this APDU-to-Station adapter; requests for them remain unsupported/fail-closed.
- Calendar Date_List and NotificationClass priority/acknowledgement values have typed decoding and candidate-model validation in the current adapter. Recipient-list initial values for NotificationClass are not accepted yet.
- The adapter currently assigns canonical component ids from the allocated object identifier and binds them to the trusted Station generation. It does not accept peer-supplied component ids or bindings.
- The dispatcher has unit coverage for typed value decoding, malformed nested values, unsupported property values, element-index reporting, and candidate validation. This is not equivalent to successful simulator wire-level interoperability or a physical-controller acceptance test.
- Segmented CreateObject APDUs remain unsupported by this C handler.
- Explicit object-identifier requests are represented in the contract. The manager must preserve the requested instance exactly or reject it; it must not silently allocate a different instance.

## Release gate

A CreateObject ACK is valid only after all of the following succeed: APDU decode → typed Creator property decode → Station manager binding resolution → model candidate validation → durable model+audit commit → correlated RPC response → ComplexACK. Any failure before commit must leave the canonical Station model unchanged.

Release acceptance still requires simulator E2E for Calendar and NotificationClass, restart persistence/readback, and explicit tests proving unsupported Creator types cannot mutate the Station model or produce a ComplexACK.
