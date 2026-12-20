# BACnet COV delivery — closure plan and evidence boundary

## Current implementation boundary

The Station Runtime owns subscriptions, publisher baselines, the bounded/coalescing delivery queue, delivery leases, retry backoff and durable snapshots. The BACnet C Worker owns BACnet/IP datalink transmission, Notification APDU encoding, Invoke-ID/TSM tracking and protocol response correlation.

The Worker does not own durable delivery state. A Worker crash leaves the Station-issued lease in the Station queue; after lease expiry Rust requeues the candidate. Delivery is therefore at-least-once across the ACK/Station-settlement crash window. A peer may receive a duplicate if the Worker dies after the peer accepted the notification but before Station persisted completion. This is intentional and must be documented in interoperability expectations.

## Changes in this block

- Added `StationRuntimeNode::start_uds_with_cov_journal` and the Windows equivalent `start_named_pipe_with_cov_journal`. They attach and recover the Station COV journal while the runtime is still Prepared, before the endpoint transfers ownership to the Station owner thread. The journal path is trusted local Host configuration, not a Worker/API field.
- Added a C transport settlement test covering preserved failure reason values for Error, Reject, Abort and TSM timeout categories. Existing transport code correlates settlement by exact BACnet source address and Invoke ID.
- The Worker pump already drains the datalink, advances TSM timers, pumps COV leases and retains a settlement event until Station accepts the complete/fail RPC.

## Journal growth and compaction

The journal currently has a hard 64 MiB ceiling. Append is fsynced and a full journal fails closed with `JournalFull`; it does not silently discard delivery state. This is a bounded-growth safety guard, **not compaction**.

Safe compaction remains open. It must preserve the last committed complete snapshot, the station identity, checksum/schema validation, finite subscription TTL accounting and queue/in-flight recovery. Replacement must be crash-safe on Linux and Windows and retain cross-process single-writer exclusion. Do not implement truncate-in-place compaction: a crash between truncate and rewrite could destroy the only recoverable snapshot.

## Required acceptance tests — not yet claimed as passing

1. **UDP end-to-end:** launch Station + C Worker + independent BACnet client on loopback; SubscribeCOV and SubscribeCOVProperty; mutate the exported source; capture and decode the actual outbound UDP Notification; verify source/destination, subscriber process, monitored object/property, values, flags and lifetime.
2. **Confirmed success:** receive ConfirmedCOVNotification at the client, return SimpleACK with matching source and Invoke ID, and verify Station commits the publisher baseline exactly once.
3. **Confirmed failures:** independently inject BACnet Error, Reject, Abort and no response/TSM timeout; verify exact source + Invoke ID correlation, preserved reason, lease failure and bounded retry/backoff. A generic transport failure-reason unit test is not a substitute for these APDU-level tests.
4. **Worker crash/restart:** kill Worker after lease claim and before send; restart and verify lease expiry requeues. Repeat after UDP send but before settlement; verify at-least-once redelivery without losing the source revision. Verify stale Worker generation cannot settle a new lease.
5. **Journal lifecycle:** launch through the production Station Node entry point with a trusted journal path; stop/restart; verify subscription TTL, publisher baseline, pending queue and in-flight lease recovery. Test wrong Station, corrupt complete record, torn tail, disk full and lock contention.
6. **Compaction:** fill multiple snapshots to the configured threshold; compact; crash at each replacement boundary; restart and prove recovery selects the last fully committed snapshot on Linux and Windows.
7. **Build/CI:** Linux and Windows Rust fmt/check/test/clippy plus C Worker build and COV unit tests. Network tests must be reported separately from codec/unit tests.

## Niagara ZIP semantic constraints

Keep object-level and property-level subscriptions distinct. Subscriber identity is source BACnet address + UDP port + subscriber process identifier, then monitored object/property. Preserve confirmed versus unconfirmed delivery. Queue limits and coalescing remain Station-owned; a protocol Worker may not silently drop a leased delivery or advance the publisher baseline.

## Status

- Station journal codec and restart-recovery unit test: implemented; prior test evidence recorded in PR history.
- Journal attachment API at Station Node and Linux production owner startup: implemented; owner-level test updated. The higher-level deployment/lifecycle composition root still must supply the trusted path and select the journal-enabled entry point.
- COV UDP sender / TSM correlation: implemented in code; independent UDP end-to-end remains unverified.
- SimpleACK/Error/Reject/Abort/timeout: dispatch hooks exist in the Worker stack; dedicated independent APDU tests remain open.
- Worker crash/restart: lease-expiry recovery model exists; process-level fault injection remains open.
- Journal hard cap: implemented.
- Safe journal compaction: not implemented.
