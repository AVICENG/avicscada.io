# BACnet Network, Point Discovery and COV — Niagara ZIP extraction

Behavioral extraction from the supplied Niagara archive, not Java code migration. Inspected BACnet runtime classes: BNetworkPort, BBacnetRouterTable, BBacnetRouterEntry, BBacnetDiscoverPointsJob, BBacnetDiscoverJob, BDiscoveryPoint, BBacnetCovWorker, BacnetCovSubscriber, BBacnetClientLayer, BBacnetNetworkLayer, BBacnetPointDeviceExt, BBacnetNetwork and BBacnetDevice.

## Network port lifecycle

BNetworkPort is a managed network-layer component, not just a socket. Its properties include networkNumber, link, status, faultCause, multiPoll, pollService, maxDevices, enabled, portId and portInfo, with explicit enable/disable actions.

Observed lifecycle: start the link and register its listener; announce the directly connected network with Network Number Is; publish/update the router entry from network number, link MAC, local port ID, port info and status; activate polling only when enabled; update status/fault cause on link/network errors; remove routes owned by the port when it stops. Port ID is a local runtime identity and is not the BACnet network number.

## Router table and DNET

BBacnetRouterTable supports add/remove, purge expired/all, remove by DNET or local port ID, lookup by DNET, lookup by network/MAC, enumerate remote DNETs and update-or-create routes. Route identity is keyed by DNET. Updating refreshes router network/MAC, port ID, optional port info and router status.

Important: getDnets(portId) excludes routes owned by that same port, returning remote DNETs behind routers. Removing a port removes all its route entries. Keep configured local ports separate from observed remote routes, route freshness/status and the DNET selection for each discovery request. Do not treat a remote DNET as a local broadcast segment.

BBacnetNetworkLayer adds routing orchestration above the table: direct-network/port lookup, remote traffic forwarding, router discovery (Who-Is-Router-To-Network / I-Am-Router-To-Network), pending DNET requests, route connection setup, and route status messages such as busy, available, reject and disconnect. Router entries carry status and last-update time; the router entry class has a 30-second busy timeout. Routing-enabled and maintain-routing-enabled are separate controls, as are minimum router update interval, router discovery timeout and router-entry lifetime. These are not interchangeable booleans.

## Point discovery

BDiscoveryPoint carries object name, object identifier, property identifier, optional array index, value, facets, point-type hint and description. BBacnetDiscoverPointsJob exposes separate discover, discoverFacets and checkForPriorityArray operations.

If ReadPropertyMultiple is advertised, Niagara requests the required property set for the target object using an RPM ReadAccessSpecification. Each property result is decoded using PropertyInfo when available. Per-property access errors are retained as individual discovery rows; one inaccessible property does not discard successful siblings. Unknown properties still get generic ASN decoding.

If RPM is not supported, Niagara falls back to individual ReadProperty calls for the required property identifiers. This is a capability-driven fallback; failures are handled per property.

Array-valued properties are distinguished from individual elements. Homogeneous returned values become an array parent with child rows using 1-based BACnet array indices. Heterogeneous values are not falsely represented as a homogeneous typed array. Element reads use RPM when available and otherwise individual indexed ReadProperty calls. A failed element is retained as an unknown/error value while other elements remain available. Array index zero is the array-length access, not an ordinary element.

Facet discovery uses device/property metadata. For AnalogValue, BinaryValue and MultiStateValue objects, the priPV facet is populated from a live Priority_Array check. Keep common object-type conventions separate from proof that the actual remote object exposes Priority_Array.

BBacnetPointDeviceExt maintains indexes of station points for fast BACnet object lookup. Its point identity hash is composed from BACnet object identifier, property identifier ordinal and array index. It also maintains an object-identifier-to-points index, because multiple station points can refer to the same BACnet object (different properties and/or array elements). Register, unregister and reregister operations update both indexes under synchronization. AVIC should use the full tuple (device identity, object type/instance, property ID, optional array index) as its canonical proxy identity; object ID alone is insufficient.

AVIC acceptance rules: preserve object/property/index identity; preserve partial success and property errors; keep array parents/elements distinct; prefer RPM only when advertised; use typed decoding where metadata exists and generic decoding otherwise; never infer writability from discovery; never auto-create Station points from discovery observations.

## COV client subscription protocol

BBacnetClientLayer exposes separate confirmed SubscribeCOV and SubscribeCOVProperty operations and corresponding unsubscribe operations. Both check that BACnet communication initiation is enabled before sending. Each operation builds the appropriate confirmed request, sends it at normal network priority, waits for a SimpleACK through the confirmed-request path, and records debug send/receive events. A send alone is therefore not successful subscription establishment.

The object-level SubscribeCOV request carries subscriber process identifier, monitored object identifier, cancellation flag and lifetime. Unsubscribe uses the same process/object identity. The property-specific variant additionally carries a property reference and COV increment; its cancellation form identifies the same process, object and property. AVIC subscription keys must consequently include device/address, subscriber process ID, object ID and, for property subscriptions, property reference. Lifetime/renewal and cancellation are explicit state transitions, not just a boolean “COV enabled”.

The same client layer receives confirmed and unconfirmed COV notifications. The exported server-side BacnetCovSubscriber is a separate mechanism: it maps subscribed local components to their COV source, and calls checkCov when the source output property or loopEnable changes. Do not conflate this local export observer with the remote client subscription manager.

## COV server dispatch worker

BBacnetCovWorker is the outgoing server-side COV notification dispatcher. It derives the recipient address from the subscription, maintains queues keyed by recipient address hash, creates a bounded queue per recipient, and has an observed default maximum queue size of 1000. On queue full it attempts coalescing of a matching queued item; if still full it emits a severe diagnostic. It signals worker threads after queue changes and supports stale-queue cleanup; the observed stale threshold is one hour.

This is not one unbounded global queue. Per-recipient isolation prevents one slow subscriber from consuming the entire dispatch backlog. AVIC must distinguish client-side SubscribeCOV/renew/cancel state from server-side notification dispatch; bound queues per recipient, define deterministic overflow/coalescing, expose counters and subscription health, and never silently drop notifications.

## AVIC implementation split

| Area | Required behavior |
|---|---|
| Network Port Manager | lifecycle, enabled/status/fault, local network number, worker generation |
| Router Table | DNET route CRUD, owner port, freshness/status, direct-vs-remote distinction |
| Device Discovery | local + selected remote DNET Who-Is, collect all I-Am during response window |
| Point Discovery | RPM/fallback ReadProperty, typed decode, partial errors, array expansion |
| Facet/Priority service | metadata facets plus live Priority_Array check |
| COV Client Manager | confirmed SubscribeCOV, property COV, ACK, lifetime, renew, cancel |
| COV Server Dispatcher | per-recipient bounded queues, coalescing, health/overflow |
| Station acceptance | explicit validation and commit; never auto-import observations |

## Remaining extraction and non-claims

This document does not claim AVIC has implemented Network Port Manager, router aging, full RPM point discovery, array expansion or COV lifecycle. The inspected COV worker is the outgoing server notification dispatcher; the client API methods were inspected for confirmed request/ACK behavior, but the complete runtime policy that decides when to subscribe, renew or cancel each point still needs a focused pass through the Niagara point proxy and COV manager. Network-layer routing transitions still need focused extraction for every message/status branch. BACnet WriteProperty and end-to-end Station writes remain separate work and must not be enabled by this extraction.

Extracted classes: BNetworkPort, BBacnetRouterTable, BBacnetRouterEntry, BBacnetNetworkLayer, BBacnetDiscoverPointsJob, BBacnetDiscoverJob, BDiscoveryPoint, BDiscoveryPointTable, BBacnetCovWorker, BacnetCovSubscriber, BBacnetClientLayer, BBacnetPointDeviceExt, BBacnetNetwork, BBacnetDevice.
