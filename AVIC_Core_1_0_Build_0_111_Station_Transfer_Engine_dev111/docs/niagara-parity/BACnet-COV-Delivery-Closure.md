# BACnet COV delivery — closure plan and evidence boundary

## Current implementation boundary

The Station Runtime owns subscriptions, publisher baselines, the bounded/coalescing delivery queue, delivery leases, retry backoff and durable snapshots. The BACnet C Worker owns BACnet/IP datalink transmission, Notification APDU encoding, Invoke-ID/TSM tracking and protocol response correlation.

The Worker does not own durable delivery state. A Worker crash leaves the Station-issued lease in the Station queue; after lease expiry Rust requeues the candidate. Delivery is therefore at-least-once across the ACK/Station-settlement crash window. A peer may receive a duplicate if the Worker dies after the peer accepted the notification but before Station persisted completion. This is intentional and must be documented in interoperability expectations.

## Changes in this block

- Added `StationRuntimeNode::start_uds_with_cov_journal` and the Windows equivalent `start_named_pipe_with_cov_journal`. They attach and recover the Station COV journal while the runtime is still Prepared.
- Added Linux `LinuxStationRuntimeOwner::start_with_cov_journal` and `start_with_bacnet_server_dispatcher_and_cov_journal`. These attach/recover the journal first, then transition Station Runtime from Prepared to Running before starting the control service. The ordinary owner entry point retains its existing contract that Runtime is already Running.
- Added a Linux C UDP loopback integration target. It uses a real BACnet/IP datalink socket and a separate UDP recipient socket, checks BVLC/NPDU/Confirmed or Unconfirmed COV APDU framing, and sends SimpleACK, Error, Reject and Abort response APDUs through the real receive/NPDU handler path; TSM timeout is driven through the real timer. The first CI execution exposed that the stack defaulted to `eth0` while the recipient listened on loopback; the test now explicitly selects `BACNET_IFACE=lo` and asserts the bound local BACnet address is 127.0.0.1. This correction is awaiting a new CI result.
- The Worker pump drains the datalink, advances TSM timers, pumps COV leases and retains a settlement event until Station accepts the complete/fail RPC.

## Journal growth and compaction

The journal currently has a hard 64 MiB ceiling. Append is fsynced and a full journal fails closed with `JournalFull`; it does not silently discard delivery state. This is a bounded-growth safety guard, **not compaction**.

Safe compaction remains open. It must preserve the last committed complete snapshot, the station identity, checksum/schema validation, finite subscription TTL accounting and queue/in-flight recovery. Replacement must be crash-safe on Linux and Windows and retain cross-process single-writer exclusion. Do not implement truncate-in-place compaction: a crash between truncate and rewrite could destroy the only recoverable snapshot.

## Required acceptance tests — not yet claimed as passing

1. **Station-to-client end-to-end:** the Linux loopback test now exercises the C Worker transport with a real independent UDP recipient socket and actual BVLC/NPDU/APDU frames. It still does not launch the full Rust Station + C Worker IPC composition or drive an exported source mutation through the entire Station pipeline; that full integration remains open.
2. **Confirmed success:** the loopback test returns a SimpleACK APDU through the datalink receive and NPDU handler path and checks the exact delivery ID/Invoke ID settlement. Station-level durable baseline commit exactly once still needs a full Station/Worker integration test.
3. **Confirmed failures:** loopback test returns Error, Reject and Abort APDUs through registered stack handlers and drives a real TSM timeout; it checks correlated delivery ID, Invoke ID and reason. Lease retry/backoff and durable Station settlement remain to be verified end-to-end.
4. **Worker crash/restart:** kill Worker after lease claim and before send; restart and verify lease expiry requeues. Repeat after UDP send but before settlement; verify at-least-once redelivery without losing the source revision. Verify stale Worker generation cannot settle a new lease.
5. **Journal lifecycle:** launch through the production Station Node entry point with a trusted journal path; stop/restart; verify subscription TTL, publisher baseline, pending queue and in-flight lease recovery. Test wrong Station, corrupt complete record, torn tail, disk full and lock contention.
6. **Compaction:** fill multiple snapshots to the configured threshold; compact; crash at each replacement boundary; restart and prove recovery selects the last fully committed snapshot on Linux and Windows.
7. **Build/CI:** Linux and Windows Rust fmt/check/test/clippy plus C Worker build and COV unit tests. Network tests must be reported separately from codec/unit tests.

## Niagara ZIP semantic constraints

Keep object-level and property-level subscriptions distinct. Subscriber identity is source BACnet address + UDP port + subscriber process identifier, then monitored object/property. Preserve confirmed versus unconfirmed delivery. Queue limits and coalescing remain Station-owned; a protocol Worker may not silently drop a leased delivery or advance the publisher baseline.

## Status

- Station journal codec and restart-recovery unit test: implemented; prior test evidence recorded in PR history.
- Journal attachment API at Station Node and Linux production owner startup: implemented; Linux owner test exercises journal initialization and owner startup. A higher-level deployment/lifecycle composition root still must supply the trusted path and select the journal-enabled entry point. Windows named-pipe Node helper exists; equivalent Windows production-owner wiring remains open.
- COV UDP sender / TSM correlation: implemented; Linux independent-recipient loopback integration test is present. The test initially failed because the BACnet stack bound its default interface rather than loopback; the interface binding fix is in the current PR head and awaits CI confirmation.
- SimpleACK/Error/Reject/Abort/timeout: actual APDU response paths are covered by the Linux loopback test source; passing execution on the corrected current head is not yet established. Full Station settlement is still open.
- Worker crash/restart: lease-expiry recovery model exists; process-level fault injection remains open.
- Journal hard cap: implemented.
- Safe journal compaction: not implemented.
