# BACnet Client COV lifecycle — Niagara parity contract

## Evidence and scope

The Niagara 4.7 archive inventory contains the distinct BACnet runtime types
`BBacnetClientCov` and `BBacnetCovSubscription`, alongside
`BBacnetCovWorker`, `BacnetPoll` and `BacnetMultiPoll`. This is evidence
that Niagara models client subscriptions separately from polling and from the
server-side COV source/worker. The archive contains compiled JAR classes rather
than Java source; this document records the behavioral target and does not
claim a bytecode-level implementation audit.

The pinned AVIC BACnet Stack revision is
`45f9831996f1a17504a790da91a4113f2974595c`. Its `bacnet/cov.h` and
`basic/service/s_cov.h` expose SubscribeCOV and SubscribeCOVProperty encoders
and `Send_COV_Subscribe_Address`. These upstream APIs should be reused by the
single BACnet C worker; AVIC must not implement a second APDU encoder.

## Existing AVIC boundary

- `avic-engineering-core::bacnet_server_cov` is **server-side** COV: remote
  clients subscribe to AVIC Station values. Its subscription registry,
  durable delivery queue and COV delivery lease are not the client subscription
  registry for AVIC monitoring remote BACnet devices.
- **Client subscription transport is wired** through Station → Host
  owner pump → the single BACnet C Worker. Rust owns desired-state WAL,
  operation state, retry/renewal deadlines and generation/epoch fencing.
  Host dispatches only against the current ACTIVE worker session and polls
  correlated status incrementally; it does not block the dispatcher waiting
  for a SimpleACK.
- The C Worker uses the pinned Stack `Send_COV_Subscribe_Address`, separates
  Station request IDs from BACnet TSM invoke IDs, and reports SimpleACK,
  Error, Abort, Reject, send failure and timeout. The ACK status carries the
  full monitored identity (device, object type/instance, process identifier,
  object-vs-property mode, property identifier and optional array index).
  Host commits the Station ACK only when every field matches the pending
  command. The acknowledged-subscription allowlist is updated only after the
  matching successful ACK; inbound COV telemetry is admitted against that
  allowlist and exact source/object/process/property identity.
- PollList/RPM remains the fallback acquisition path. After a matching SubscribeCOV SimpleACK is admitted and persisted, Station Runtime resolves the COV object/property through the signed Station topology to exactly one Device and one Station Point + BacnetProxyExt, then omits that Point from cyclic Fast/Normal/Slow PollLists. DIBS `pollNow()` remains an explicit forced poll. A pending initial subscription stays polled; an ACK-confirmed subscription (including renewal-pending) suppresses cyclic polling. Failure, renewal timeout or Worker restart restores polling. Ambiguous duplicate device/proxy identities remain polled (fail-safe).
  The WAL continues to persist protocol-level desired intent; Point identity is re-resolved from the signed Station model rather than duplicated into the C Worker. Full BACnet route/port identity is still an open binding dimension.
- Client and server COV remain separate: server delivery leases and outbound
  notification transport do not prove client subscription parity.

## Required client-side ownership model

1. **Station desired state (Rust):** one canonical record per
   Station point + remote device + monitored object/property/array index.
   Record the subscriber process identifier, confirmed/unconfirmed mode,
   lifetime, optional COV increment, Station generation, revision and desired
   state (Active / Cancelled). The record must be tied to the canonical
   BACnet ProxyExt, not a UI-only point or a worker-local discovery cache.
2. **Host reconciliation:** derive the worker command only from the current
   Station generation and trusted BACnet device binding. A worker restart,
   epoch change, device rebind or Station generation change invalidates prior
   transport confirmation and triggers reconciliation from Station desired
   state.
3. **C worker transport:** use the pinned stack's
   `Send_COV_Subscribe_Address` for object subscriptions and its property
   variant for SubscribeCOVProperty. Correlate each invoke ID with the exact
   device endpoint and requested subscription. Return success only after a
   matching SimpleACK; surface BACnet Error, Reject, Abort, timeout and
   send failure distinctly. Cancellation is a SubscribeCOV request with
   cancellation set and lifetime zero; it is not local-only deletion.
4. **Renewal:** renew before the confirmed server-side lifetime expires.
   Station monotonic time owns the deadline. A successful transport ACK
   updates the confirmed transport revision; a timeout must not extend the
   Station's confirmed-until deadline. Match Niagara's
   `BBacnetDevice.subscribeCov` behavior by clamping requested client
   subscription lifetimes to at least 300 seconds. Apply the same normalized
   lifetime to the durable Station intent, renewal deadline and C Worker APDU;
   cancellation remains the separate lifetime-zero operation.
5. **Notification admission:** accept a notification only when its source
   endpoint, initiating device, subscriber process identifier, monitored
   object and delivered property/index match an active Station-desired
   subscription confirmed for the current worker binding. Reject unsolicited,
   stale-generation and stale-worker notifications. Status_Flags (property
   111) must be validated before publishing values; a cold/invalid flags cache
   falls back to PollList and must never manufacture GOOD quality.
6. **Fallback and recovery:** on subscription failure, expiry or restart,
   retain polling. Re-subscribe with bounded backoff; do not mark the point
   event-driven until the current subscription is ACK-confirmed. Cancellation
   and point removal must stop renewal and send a best-effort network cancel
   while Station revokes local desired state durably.

## COV Increment — implemented, awaiting CI

The optional increment is represented in the Station model as a validated
BACnet REAL wrapper (IEEE-754 bits), separate from `CovKey` identity. It is
stored in `CovDesiredSubscription` with a serde default and omitted again when
absent. This preserves the original version-1 WAL subscription shape and
checksum, so legacy records recover with no increment configured. Subscribe,
renew, retry and Worker-restart replay retain the same value.

The Host control request parser accepts an optional finite, non-negative
BACnet REAL only for property subscriptions; it rejects object-level and
cancellation use, and audits the configured threshold. The direct engineer
command path calls the increment-aware Station API and sends the effective
Station value (including a persisted value on renew) to the Worker. The
automatic replay IPC builder uses the same model value. The C Worker allowlist
accepts it only on SubscribeCOVProperty, rejects negative, non-finite,
object-level and cancellation values, and assigns the decoded value to the
pinned stack's `covIncrementPresent` / `covIncrement` fields.
The shared Host payload builder also carries `timeout_ms`. Replay derives
the configured Worker timeout and bounds each COV transaction by the smaller
of that value and the Station's 10-second request deadline. Direct engineer
requests are checked against both limits. The C Worker accepts a per-command
timeout no greater than its configured timeout, preventing the old exact-
equality mismatch while keeping Station and Worker deadlines aligned.

The pinned stack encoder emits the optional REAL context field; omission
continues to use the remote object's default behavior rather than zero.

Rust tests cover validation, legacy WAL compatibility, durable WAL round-trip,
restart replay and Host IPC serialization. The existing C property-subscription
codec test checks the encoded/decoded increment. Linux and Windows CI for the
current branch revision remain pending; the Niagara compliance row stays
Not verified until those checks complete.

## Inbound COV notification admission

The C Worker maintains a bounded 255-entry notification allowlist that is
separate from the transient TSM transaction table. The matching SimpleACK
callback correlates the remote source address and BACnet invoke ID, then
installs/removes the allowlist entry synchronously before returning to the
receive loop. This ordering matters: a notification can arrive immediately
after the SimpleACK and before Host's next status poll. Delaying allowlist
activation until that poll would incorrectly drop the first notification.
A capacity failure is retained as a terminal transaction result rather than
reported as an acknowledged subscription. Worker stop clears the volatile
allowlist, and Station restart reconciliation repopulates it by replaying
durable intent.

Before publishing COV values to Station telemetry, the Worker requires the
source BACnet address, initiating device instance, subscriber process ID,
monitored object, and property/array reference to match an acknowledged
subscription. Object subscriptions admit Present_Value and Status_Flags;
property subscriptions admit the exact monitored property/index plus
Status_Flags. Unsolicited, stale, wrong-process, wrong-object, wrong-property
and wrong-source notifications are dropped before quality or value updates.

Dedicated C tests cover source/process/object/property/index mismatch,
Status_Flags handling, object subscriptions, unsubscribe removal, capacity,
and reset behavior. The registry unit tests verify exact source/process/object/property/index
matching, unsubscribe removal and reset behavior. In production, the Host
status path calls the registry commit only after the Worker reports the
matching successful SimpleACK. The receive-loop callback ordering is covered
by code inspection; a full stack-level test that injects a notification
immediately after SimpleACK is still outstanding. Linux and Windows execution is required before
claiming this gate verified.

## Client desired-state WAL — implemented, awaiting verification

The current `BacnetClientCovJournalStore` is a separate Station-owned journal
for client subscription intent. It uses checksummed full-state records and
holds both a stable sidecar lock and the journal inode lock. Its current
limits are 32 MiB, 128 KiB per record and 65,536 records.

The client journal now compacts to the latest checksummed desired-state
snapshot when it reaches 8 MiB or 4,096 records, and before an append would
exceed the 32 MiB / 65,536-record limits. Compaction writes a same-directory
temporary file, fsyncs it, atomically replaces the journal, reopens the
replacement, and syncs the parent directory on Unix. The snapshot sequence is
renumbered to one during compaction so recovery continues to validate the
retained record. A regression test drives the record threshold, verifies the
journal remains bounded, checks that the Station single-writer lock survives,
and reopens the latest desired state.

On Unix, the replacement inode lock is held across rename. On Windows, the
journal handles must be closed for replacement; the stable sidecar lock remains
held while the compatibility inode lock is released and reacquired. The
server-side COV delivery journal remains a separate implementation and is not
used as evidence for this client-WAL behavior.

The code and regression test are committed, but Linux and Windows CI results
for this exact revision are still required. Crash injection at each replacement
boundary is also outstanding. Until those checks pass, treat client-COV WAL
compaction as implemented but not fully verified.

## Acceptance tests before claiming Niagara client-COV parity

- SubscribeCOV and SubscribeCOVProperty encode the expected object/property
  references, process ID, confirmed flag, lifetime and increment.
- Only a matching SimpleACK activates the subscription; Error/Reject/Abort,
  wrong source, wrong invoke ID and timeout do not.
- Renewal changes the confirmed expiry only after ACK; cancellation is
  idempotent and removes the active transport record only after the cancel
  outcome is recorded.
- Worker restart replays desired subscriptions exactly once per current
  binding; stale worker/generation responses cannot reactivate old records.
- Notifications with wrong source, process ID, object, property or array index
  are rejected; unconfirmed and confirmed notifications follow their
  corresponding protocol handling.
- A cold or invalid Status_Flags sample never yields GOOD telemetry; PollList
  establishes a trusted baseline and continues when COV is unavailable.
- Tests cover duplicate subscription requests, bounded capacity, invoke-ID
  exhaustion, lifetime zero, finite lifetime, renewal races and cancellation
  racing with notification delivery.

Current status: **Implemented in the Station/Host/C Worker code path; not yet
verified as full Niagara client-COV parity.** The remaining acceptance gaps
are stack-level ACK-to-notification ordering, confirmed/unconfirmed notification
delivery on a live BACnet/IP device or simulator, PollList baseline/fallback
integration, renewal and cancellation races, and crash-injected WAL compaction
on Linux and Windows. Keep the Niagara compliance row at **Implemented /
verification pending** until those tests pass. Server-side COV remains a
separate feature and must not be counted as client-COV evidence.
