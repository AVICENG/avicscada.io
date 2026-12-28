# BACnet Network, Point Discovery and COV — Niagara ZIP extraction

Behavioral extraction from the supplied Niagara archive, not Java code migration. Inspected BACnet runtime classes: BNetworkPort, BBacnetRouterTable, BBacnetRouterEntry, BBacnetDiscoverPointsJob, BBacnetDiscoverJob, BDiscoveryPoint, BBacnetCovWorker, BacnetCovSubscriber, BBacnetClientLayer, BBacnetNetworkLayer, BBacnetPointDeviceExt, BBacnetProxyExt, BBacnetTuningPolicy, PollListEntry, PollList, BBacnetPoll, BBacnetMultiPoll, CovHandler, BBacnetNetwork and BBacnetDevice.

## Network port lifecycle

BNetworkPort is a managed network-layer component, not just a socket. Its properties include networkNumber, link, status, faultCause, multiPoll, pollService, maxDevices, enabled, portId and portInfo, with explicit enable/disable actions.

Observed lifecycle: start the link and register its listener; announce the directly connected network with Network Number Is; publish/update the router entry from network number, link MAC, local port ID, port info and status; activate polling only when enabled; update status/fault cause on link/network errors; remove routes owned by the port when it stops. Port ID is a local runtime identity and is not the BACnet network number.

## Router table and DNET

BBacnetRouterTable supports add/remove, purge expired/all, remove by DNET or local port ID, lookup by DNET, lookup by network/MAC, enumerate remote DNETs and update-or-create routes. Route identity is keyed by DNET. Updating refreshes router network/MAC, port ID, optional port info and router status.

Important: getDnets(portId) excludes routes owned by that same port, returning remote DNETs behind routers. Removing a port removes all its route entries. Keep configured local ports separate from observed remote routes, route freshness/status and the DNET selection for each discovery request. Do not treat a remote DNET as a local broadcast segment.

BBacnetNetworkLayer adds routing orchestration above the table: direct-network/port lookup, remote traffic forwarding, router discovery (Who-Is-Router-To-Network / I-Am-Router-To-Network), pending DNET requests, route connection setup, and route status messages such as busy, available, reject and disconnect. Router entries carry status and last-update time; the router entry class has a 30-second busy timeout. Routing-enabled and maintain-routing-enabled are separate controls, as are minimum router update interval, router discovery timeout and router-entry lifetime. These are not interchangeable booleans.

### Router message behavior extracted

- Who-Is-Router-To-Network is ignored when routing is disabled. A request for a directly connected network is answered with I-Am-Router-To-Network on the requesting source network, except when the request originates on that same network. A request for a remote network is answered from a known route only when that route is not on the incoming port. If no route is known, the request may be forwarded to the other active ports.
- A request without a specific DNET asks for reachable remote networks; the router table's getDnets(incomingPortId) result is returned in I-Am-Router-To-Network.
- I-Am-Router-To-Network validates the advertised networks against local network configuration. If invalid and maintain-routing is false, Niagara disables routing rather than accepting an inconsistent topology. Valid advertisements update routes as OK, release pending NPDUs for those DNETs, and propagate the router advertisement to other healthy ports.
- I-Could-Be-Router-To-Network records the route with routerNotConnected status; it is not treated as an active usable route.
- Reject-Message-To-Network changes the matching route status: reject reason 1 marks routerUnavailable, reason 2 marks routerBusy; reason 3 is treated specially and does not take either transition.
- Router busy/available messages have dedicated handlers and route states. A busy route is time-bounded (30 seconds in BBacnetRouterEntry); it must not be interpreted as permanent route deletion.
- Pending application/network packets for an unresolved DNET are held until route discovery completes, then drained for that DNET. AVIC should bound this pending queue and surface expiry/failure rather than silently dropping traffic.
- Network Number Is / What-Is-Network-Number are distinct from router discovery. Local port announcement and remote route discovery must not be merged into one “network found” state.

## Point discovery

BDiscoveryPoint carries object name, object identifier, property identifier, optional array index, value, facets, point-type hint and description. BBacnetDiscoverPointsJob exposes separate discover, discoverFacets and checkForPriorityArray operations.

If ReadPropertyMultiple is advertised, Niagara requests the required property set for the target object using an RPM ReadAccessSpecification. Each property result is decoded using PropertyInfo when available. Per-property access errors are retained as individual discovery rows; one inaccessible property does not discard successful siblings. Unknown properties still get generic ASN decoding.

If RPM is not supported, Niagara falls back to individual ReadProperty calls for the required property identifiers. This is a capability-driven fallback; failures are handled per property.

Array-valued properties are distinguished from individual elements. Homogeneous returned values become an array parent with child rows using 1-based BACnet array indices. Heterogeneous values are not falsely represented as a homogeneous typed array. Element reads use RPM when available and otherwise individual indexed ReadProperty calls. A failed element is retained as an unknown/error value while other elements remain available. Array index zero is the array-length access, not an ordinary element.

Facet discovery uses device/property metadata. For AnalogValue, BinaryValue and MultiStateValue objects, the priPV facet is populated from a live Priority_Array check. Keep common object-type conventions separate from proof that the actual remote object exposes Priority_Array.

BBacnetPointDeviceExt maintains indexes of station points for fast BACnet object lookup. Its point identity hash is composed from BACnet object identifier, property identifier ordinal and array index. It also maintains an object-identifier-to-points index, because multiple station points can refer to the same BACnet object (different properties and/or array elements). Register, unregister and reregister operations update both indexes under synchronization. AVIC should use the full tuple (device identity, object type/instance, property ID, optional array index) as its canonical proxy identity; object ID alone is insufficient.

AVIC acceptance rules: preserve object/property/index identity; preserve partial success and property errors; keep array parents/elements distinct; prefer RPM only when advertised; use typed decoding where metadata exists and generic decoding otherwise; never infer writability from discovery; never auto-create Station points from discovery observations.

## Polling fallback and scheduler

BBacnetTuningPolicy keeps four separate point-level settings: poll frequency, use COV, use confirmed COV and COV subscription lifetime. It does not replace the device's COV capacity or the port's poll service.

BBacnetPoll runs a poll scheduler with fast, normal and slow buckets plus a separate DIBS (do-it-because-I-said-so) queue for immediate/forced reads. The scheduler checks DIBS first, then processes the fast, normal and slow buckets, respecting each bucket's next-due tick and rotating through its poll-list queue. It tracks cycle and poll statistics and periodically checks bucket configuration/rebuilds statistics. A forced read is therefore not just a flag on the point; it enters the immediate-read scheduling path.

PollList groups work by BACnet device/address. A list is associated with one device, tracks aggregate encoded data size, entries, polling/done state and failure count. PollListEntry carries object ID, property ID, array index, device, pollable, data-size estimate and execution context. Point proxy poll lists include Present_Value plus optional metadata reads such as Status_Flags (111), Event_State (36), Priority_Array (87) and Reliability (103) when the point facets/configuration require them. The scheduler can therefore read the point and its configured metadata together, rather than blindly polling only Present_Value.

The poll service supports dynamic subscribe/unsubscribe and rebuild/redistribution of lists. It tracks device/point/object/virtual counts and fast/normal/slow cycle metrics. Failed poll lists maintain a failure count; this is part of scheduler health and should be observable in AVIC. The multi-poll variant adds configurable worker threads and maximum DIBS polling, while the basic poll service is a single worker.

AVIC polling parity:
- DIBS/force-read must be scheduled separately from ordinary cyclic polling.
- Preserve fast/normal/slow frequency classes and rescheduling; do not make all points share one fixed interval.
- Batch work by device/address and respect request payload/encoded-size constraints.
- Preserve per-point property/index identity in each batch.
- Poll metadata properties only when configured/faceted, not indiscriminately.
- When COV is unavailable or rejected, the point must remain active in polling; on successful COV transition it leaves polling; cancellation/failure transitions it back without losing point state.
- Surface queue delay, poll failures, retry state, and cycle statistics.

## COV client subscription lifecycle

BBacnetProxyExt does not simply mark a point “COV enabled”. It uses an explicit subscription state machine:
- 0 = unsubscribed;
- 1 = polled;
- 2 = COV active;
- 3 = COV pending;
- 4 = polled pending/fallback;
- 5 = COV pending while an existing COV state is being reconciled.

The readSubscribed path attempts COV only when the tuning policy requests it, the device has capacity (canAddCov), the object type supports COV for that device, and the proxy property is Present_Value (property 85). On that path Niagara submits SubscribeCOV and immediately forces a read to initialize the value. Otherwise it joins the device/network poll service. If COV subscription fails or capacity is exhausted, Niagara ensures the point is polled and exposes the polled state rather than leaving the point dead. readUnsubscribed cancels remote COV when active, or removes the point from polling, cancels its scheduled ticket and resets the state.

Tuning-policy changes trigger unsubscribe/resubscribe while the point is active. Proxy start registers the point identity index; stop unregisters it. A changed BACnet device-object/property reference causes unsubscribe then resubscribe. The proxy also exposes useConfirmedCov and a per-policy subscription lifetime.

BBacnetDevice.canAddCov requires device-level Use COV to be enabled and current subscriptions to be below Max COV Subscriptions. subscribeCov uses subscriber process ID 1, clamps the requested lifetime to at least 300 seconds, uses the tuning policy's confirmed/unconfirmed preference, and waits for the confirmed-request SimpleACK. On success it removes the point from polling and increments the subscription count; on failure it adds/keeps polling and marks the point polled-pending. Unsubscribe sends the matching process/object cancellation and decrements the count after the request succeeds. AVIC should preserve the important distinction between requested COV, pending COV, active COV and polling fallback.

BBacnetClientLayer also has property-specific SubscribeCOVProperty/UnsubscribeCOVProperty methods with a property reference and COV increment. These are distinct from the ordinary Present_Value point subscription path and must not be collapsed into one request type.

## COV notification receive and server dispatch

CovHandler accepts SubscribeCOV requests only for a local exported object that exists and implements the COV source contract; otherwise it returns a BACnet error. It creates a subscription record containing recipient address/process ID, monitored object, confirmed-notification preference and lifetime; it seeds the last value from the exported point, starts the lifetime timer and registers the subscription with the source. The property-specific path validates the monitored property and tracks the property reference/increment separately.

For incoming confirmed COV notifications, Niagara processes the notification then returns SimpleACK. Unconfirmed notifications are processed without an ACK. Notification routing first resolves the initiating device identifier to a configured BACnet device; an unmapped device is ignored. For a mapped device, the handler updates device liveness, resolves the monitored object and applies returned property values/status flags to the corresponding point/device state. Status flags are handled separately from the point's Present_Value.

BBacnetCovWorker is the outgoing server-side COV notification dispatcher. It derives the recipient address from the subscription, maintains queues keyed by recipient address hash, creates a bounded queue per recipient, and has an observed default maximum queue size of 1000. On queue full it attempts coalescing of a matching queued item; if still full it emits a severe diagnostic. It signals worker threads after queue changes and supports stale-queue cleanup; the observed stale threshold is one hour.

BacnetCovSubscriber is yet another distinct server-side observer: it maps subscribed local components to their COV source and calls checkCov when the source output property or loopEnable changes. Do not conflate this local export observer, incoming client COV notifications, remote client subscriptions, and outgoing server notification dispatch.

## AVIC implementation split

| Area | Required behavior |
|---|---|
| Network Port Manager | lifecycle, enabled/status/fault, local network number, worker generation |
| Router Table | DNET route CRUD, owner port, freshness/status, direct-vs-remote distinction |
| Device Discovery | local + selected remote DNET Who-Is, collect all I-Am during response window |
| Point Discovery | RPM/fallback ReadProperty, typed decode, partial errors, array expansion |
| Facet/Priority service | metadata facets plus live Priority_Array check |
| Poll Scheduler | DIBS, fast/normal/slow buckets, per-device batches, metadata reads, retry/health |
| COV Client Manager | explicit state machine, capacity, confirmed ACK, lifetime, renew, cancel, polling fallback |
| COV Server | validate exported source, subscription timer, confirmed/unconfirmed notification, bounded per-recipient dispatch |
| Station acceptance | explicit validation and commit; never auto-import observations |

## Remaining extraction and non-claims

This document does not claim AVIC has implemented Network Port Manager, router aging, full RPM point discovery, array expansion, Niagara-equivalent poll scheduling or COV lifecycle. The extracted point proxy state machine, scheduler and COV server behavior are semantic requirements only. The precise timer/renewal scheduling and all BACnet error mapping branches still need a focused pass through the remaining Niagara methods. BACnet WriteProperty and end-to-end Station writes remain separate work and must not be enabled by this extraction.

Extracted classes: BNetworkPort, BBacnetRouterTable, BBacnetRouterEntry, BBacnetNetworkLayer, BBacnetDiscoverPointsJob, BBacnetDiscoverJob, BDiscoveryPoint, BDiscoveryPointTable, BBacnetCovWorker, BacnetCovSubscriber, BBacnetClientLayer, BBacnetPointDeviceExt, BBacnetProxyExt, BBacnetTuningPolicy, PollListEntry, PollList, BBacnetPoll, BBacnetMultiPoll, CovHandler, BBacnetNetwork, BBacnetDevice.

## Niagara COV server handler — bytecode correction and AVIC boundary

Direct inspection of `CovHandler.processSubscribeCovRequest/processSubscribeCovPropertyRequest`, `BBacnetCovSubscription` and `BacnetCovSubscriber` confirms that the subscriber identity is the BACnet source address plus subscriber process identifier, not the remote Device Object instance. The AVIC COV model now keys subscriptions by source address, UDP port and process ID, followed by monitored object/property identity.

Niagara SubscribeCOV behavior verified from bytecode:

- The monitored object must exist and implement `BIBacnetCovSource`; an unknown object returns OBJECT/31, a non-COV export returns PROPERTY/45, and a missing backing object returns DEVICE/1000.
- Lifetime values above `INT32_MAX` return SERVICES/37. A cancellation removes the matching address/process/object subscription when present and still returns SimpleACK when no matching record exists.
- A renewal updates `issueConfirmedNotifications` and restarts the source timer. A new subscription captures the current output value, starts its timer and registers the subscription.
- SubscribeCOVProperty additionally validates the requested property against the export Property_List. Niagara rejects Object_Name, Object_Identifier, Object_Type, Description and Property_List monitoring with PROPERTY/44.
- `BBacnetCovWorker` is a distinct asynchronous delivery worker with bounded per-device queues and configurable worker threads; transport delivery/acknowledgement is not performed inside the subscription decoder.

AVIC client and server COV are separate paths and must be assessed separately.

**Client-side subscription (AVIC monitors a remote BACnet device):** the C Worker registers the confirmed SubscribeCOV SimpleACK handler and implements the mutating `cov_subscription` command plus non-consuming `cov_subscription_status` lookup. It uses the pinned Stack `Send_COV_Subscribe_Address`; the Stack allocates the BACnet Invoke ID, while the Station request ID remains a separate correlation token. The Worker retains bounded transaction state, maps SimpleACK/Error/Abort/Reject/timeout to terminal results, and only calls `avic_bacnet_cov_client_apply` after a matching successful SimpleACK. Inbound confirmed/unconfirmed COV notifications are admitted against that acknowledged registry before telemetry publication. Worker stop clears the volatile registry; durable desired intent and Host reconciliation belong to Rust Station/Host, not the C Worker. These code paths do not by themselves prove end-to-end restart/rebind behavior or physical-device interoperability; those remain acceptance tests.

**Server-side subscription (a remote BACnet client monitors AVIC Station values):** this is a distinct Rust Station subscription model and C Worker notification delivery path. It must not be counted as client subscription parity. The server-side requirements remain APDU/RPC registration, Station ownership and renewal/expiry, outbound confirmed/unconfirmed notification delivery and acknowledgement, and independent client verification.

## AVIC Host PollList binding correction — 2026-12-23

The Host PollList resolver now preserves the signed Station Artifact's optional BACnet array index instead of rejecting indexed bindings and forcing every request to `BACNET_ARRAY_ALL`:

- missing or explicit-null `array_index` maps to `u32::MAX` / `BACNET_ARRAY_ALL`;
- positive indices `1..=4_194_303` remain exact array-element reads;
- index `0` is reserved for Niagara's array-length discovery request, not a Station Point element, so Host PollList resolution rejects it;
- the reserved `u32::MAX` value is also rejected when supplied explicitly, preventing ambiguity with an unindexed property.

The existing C Worker PollList path already places each item's exact `array_index` into the RPM ReadAccessSpecification and into individual ReadProperty fallback requests. Regression coverage in `host_instance_table.rs` checks unindexed, index-zero, indexed-element, and reserved-sentinel cases. This closes the Host binding-to-Worker identity gap for array-backed points; it does not claim fresh CI execution or physical-device acceptance.
