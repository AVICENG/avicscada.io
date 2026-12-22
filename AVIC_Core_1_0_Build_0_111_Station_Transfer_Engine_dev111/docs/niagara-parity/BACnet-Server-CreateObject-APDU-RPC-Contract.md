# BACnet Server CreateObject APDU → Station RPC Contract

## Scope

This document records the first integrated wire-to-Station bridge for BACnet confirmed CreateObject on the single BACnet integration branch. It does not claim that the Niagara typed Creator manager composition is complete.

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

The RPC service is `create_object`. The Station dispatcher:

1. Validates the request envelope, Station generation, Worker epoch and trusted ingress binding.
2. Resolves the BACnet peer to a configured Station principal and authorizes the peer.
3. Enforces the Station CreateObject policy and Niagara built-in Creator registry (Calendar 6, EventEnrollment 9, NotificationClass 15, Schedule 17, TrendLog 20).
4. Requires an explicit object-create authorization callback.
5. Requires a Station manager callback to decode each raw initial value for its target property, resolve canonical Station components/bindings, invoke the typed Creator, and return the actual created Object Identifier.
6. Verifies the manager's result matches the requested object type/optional explicit instance and that the candidate device model validates and contains the created object.
7. Persists the candidate model and lifecycle audit in one durable commit callback.
8. Swaps the live model only after durable commit, then returns the created Object Identifier for ComplexACK encoding.

No principal, permission, binding, component identity, lease or generation is accepted from the BACnet APDU payload.

## Fail-closed behavior and remaining work

- If policy, authorization, manager, or durable commit callbacks are absent, the dispatcher returns Abort. It never fabricates a successful CreateObject ACK.
- The Station manager callback is an explicit integration seam; it is not yet wired to the five concrete Niagara typed Creator implementations.
- The initial-value bytes are transported losslessly but are not yet decoded by a production typed Station manager. Each Creator still needs property-specific Niagara-semantic decoding and rollback tests. The RPC outcome now carries `first_failed_element_number` through the C CreateObject-Error encoder; a typed manager must report the original one-based List of Initial Values index when a property fails.
- Explicit object-identifier requests are represented in the contract. The manager must preserve the requested instance exactly or reject it; it must not silently allocate a different instance.
- No successful wire-level CreateObject interoperability or simulator E2E is claimed until the Station manager, durable store and real C Worker path are connected and tested.

## Release gate

A CreateObject ACK is valid only after all of the following succeed: APDU decode → typed Creator property decode → Station manager binding resolution → model candidate validation → durable model+audit commit → correlated RPC response → ComplexACK. Any failure before commit must leave the canonical Station model unchanged.
