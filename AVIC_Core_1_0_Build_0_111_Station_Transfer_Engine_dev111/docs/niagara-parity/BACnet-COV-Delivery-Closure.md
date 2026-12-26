# BACnet COV delivery — closure plan and evidence boundary

## Current implementation boundary

The Station Runtime owns subscriptions, publisher baselines, the bounded/coalescing delivery queue, delivery leases, retry backoff and durable snapshots. The BACnet C Worker owns BACnet/IP datalink transmission, Notification APDU encoding, Invoke-ID/TSM tracking and protocol response correlation.

The Worker does not own durable delivery state. A Worker crash leaves the Station-issued lease in the Station queue; after lease expiry Rust requeues the candidate. Delivery is therefore at-least-once across the ACK/Station-settlement crash window. A peer may receive a duplicate if the Worker dies after the peer accepted the notification but before Station persisted completion. This is intentional and must be documented in interoperability expectations.

## Changes in this block

- Added `StationRuntimeNode::start_uds_with_cov_journal` and the Windows equivalent `start_named_pipe_with_cov_journal`. They attach and recover the Station COV journal while the runtime is still Prepared.
- Added Linux `LinuxStationRuntimeOwner::start_with_cov_journal` and `start_with_bacnet_server_dispatcher_and_cov_journal`. These attach/recover the journal first, then transition Station Runtime from Prepared to Running before starting the control service. The ordinary owner entry point retains its existing contract that Runtime is already Running.
- Added a Linux C UDP loopback integration target. It uses a real BACnet/IP datalink socket and a separate UDP recipient socket, checks BVLC/NPDU/Confirmed or Unconfirmed COV APDU framing, and sends SimpleACK, Error, Reject and Abort response APDUs through the real receive/NPDU handler path; TSM timeout is driven through the real timer. The first CI execution exposed that the stack defaulted to `eth0` while the recipient listened on loopback; the test now explicitly selects `BACNET_IFACE=lo` and asserts the bound local BACnet address is 127.0.0.1. This correction passed BACnet C Worker CI on commit `6b90e260d22df36052155bd4d712a55a0657375c`: Linux CTest reported 18/18 passing including `bacnet-server-cov-udp-loopback`; Windows BACnet Worker CI and the libFuzzer/ASan/UBSan job also passed on that commit. These results validate the C Worker UDP loopback only, not the full Station/Worker IPC composition.
- The Worker pump drains the datalink, advances TSM timers, pumps COV leases and retains a settlement event until Station accepts the complete/fail RPC.

## Journal growth and compaction

The journal has a hard 64 MiB ceiling and now compacts automatically at 8 MiB and before an append would exceed the hard ceiling. It retains only the latest fully committed snapshot, which includes Station identity, checksum/schema, subscription TTL, publisher baselines and pending/in-flight queue state.

Compaction writes a same-directory temporary file, applies private permissions on Unix, writes and fsyncs the complete committed snapshot, atomically replaces the journal (POSIX rename on Unix; `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)` on Windows), syncs the parent directory on Unix, and keeps the replacement handle as the active writer. A stable `<journal>.lock` sidecar is held for the lifetime of the store. The journal inode is also locked for rolling-upgrade compatibility with older binaries that only lock the data file. On Unix the replacement inode lock is held before rename. On Windows, the temp inode byte-range lock is released immediately before `MoveFileExW` because Windows rejects replacement of the locked source inode; it is reacquired immediately after replacement while the stable sidecar lock remains held. If reacquisition fails, compaction fails closed. This Windows transition still requires runtime and concurrent mixed-version validation; do not claim uninterrupted legacy-inode exclusion until that test passes. No truncate-in-place rewrite is used.

Unit tests verify that compaction shrinks repeated snapshots, preserves recovery, and continues rejecting a second writer before and after inode replacement. A separate journal restart test persists an in-flight COV lease, reopens the WAL with a new monotonic clock origin, requeues the delivery, and verifies at-least-once redelivery with the same source revision and incremented attempt. It also submits the pre-crash delivery ID after reissue and verifies that the stale settlement is inert and cannot complete the new in-flight delivery. Crash-at-each-replacement-boundary testing and Windows runtime execution remain required before calling the durability behavior fully proven.

## Required acceptance tests — not yet claimed as passing

1. **Station-to-client end-to-end:** the Linux loopback test now exercises the C Worker transport with a real independent UDP recipient socket and actual BVLC/NPDU/APDU frames. It still does not launch the full Rust Station + C Worker IPC composition or drive an exported source mutation through the entire Station pipeline; that full integration remains open.
2. **Confirmed success:** the loopback test returns a SimpleACK APDU through the datalink receive and NPDU handler path and checks the exact delivery ID/Invoke ID settlement. Station-level durable baseline commit exactly once still needs a full Station/Worker integration test.
3. **Confirmed failures:** loopback test returns Error, Reject and Abort APDUs through registered stack handlers and drives a real TSM timeout; it checks correlated delivery ID, Invoke ID and reason. Lease retry/backoff and durable Station settlement remain to be verified end-to-end.
4. **Worker crash/restart:** the Rust Supervisor test launches the real digest-pinned BACnet C Worker, kills its OS process and verifies watchdog restart with a new PID/generation. A second Linux-only Station/Worker E2E receives a real confirmed COV UDP datagram, kills the C Worker before SimpleACK/settlement, reopens the Station WAL, verifies the same source revision is requeued as attempt 2, commits the retry and reopens the WAL to verify no pending delivery remains. A separate Station-owner test keeps Station live while revoking the old Worker binding, expires its lease, and verifies a replacement authenticated binding claims a new delivery ID; the stale binding cannot settle its old ID. The service-level test replays the replacement Worker's identical settlement RPC to model a lost response and verifies the durable terminal receipt is idempotent; this is not yet a transport-level dropped-response test. The live-rebind test uses simulated process identities, not a second real C Worker. Exact-head CI is pending; full real-Worker rebind in the same live Station process and dropped-RPC-response fault injection remain open.
5. **Journal lifecycle:** launch through the production Station Node entry point with a trusted journal path; stop/restart; verify subscription TTL, publisher baseline, pending queue and in-flight lease recovery. Test wrong Station, corrupt complete record, torn tail, disk full and lock contention.
6. **Compaction/restart:** unit coverage verifies latest-snapshot recovery, stable lock exclusion across replacement, and in-flight COV lease requeue after WAL reopen. Still required: process crash at each replacement boundary and Windows runtime evidence.
7. **Build/CI:** Linux and Windows Rust fmt/check/test/clippy plus C Worker build and COV unit tests. Network tests must be reported separately from codec/unit tests.

## Niagara ZIP semantic constraints

Keep object-level and property-level subscriptions distinct. Subscriber identity is source BACnet address + UDP port + subscriber process identifier, then monitored object/property. Preserve confirmed versus unconfirmed delivery. Queue limits and coalescing remain Station-owned; a protocol Worker may not silently drop a leased delivery or advance the publisher baseline.

## Status

- Station journal codec and restart-recovery unit test: implemented; prior test evidence recorded in PR history.
- Journal attachment API at Station Node and Linux production owner startup: implemented; Linux owner test exercises journal initialization and owner startup. A higher-level deployment/lifecycle composition root still must supply the trusted path and select the journal-enabled entry point. Windows named-pipe Node helper exists; equivalent Windows production-owner wiring remains open.
- COV UDP sender / TSM correlation: implemented; independent-recipient Linux loopback test passed 18/18 CTest tests on commit `6b90e260d22df36052155bd4d712a55a0657375c`.
- SimpleACK/Error/Reject/Abort/timeout: actual APDU response paths are covered by the Linux loopback test and that loopback job passed on the commit above. Full Station settlement and durable baseline commit exactly once remain open.
- Worker crash/restart: real C Worker process kill/restart, real COV UDP crash-before-ACK with Station WAL requeue, and live Station replacement-binding lease recovery tests are present. Exact-head Linux/Windows Rust Supervisor and BACnet Worker execution is pending; the live replacement-binding test uses simulated process identities.
- Journal hard cap: implemented (64 MiB).
- Automatic compaction: implemented at 8 MiB and before hard-cap rejection; stable sidecar writer lock; Unix atomic rename and Windows write-through replacement path. Unit test added; crash-injection and Windows runtime evidence remain open.


## Exact-head CI failure analysis and corrective follow-up (2026-12-20)

- Exact-head CI for commit `edccff613d513783219d693e4538ab0493988e81` reached the Rust runtime test suites on Linux and Windows; both runtime jobs failed in two new COV journal tests, not in formatting or compilation.
- `journal_restart_requeues_in_flight_cov_delivery_for_worker_redelivery` claimed the retry at the same monotonic tick as recovery. The queue correctly applies its 25 ms first retry backoff, so the test was wrong. Commit `6ea5e05a80835f6dfed0ccf1adab25191bb1ac71` advances the test clock to the retry eligibility boundary (30 ms) and retains the backoff assertion.
- Windows `compaction_keeps_latest_snapshot_and_stable_single_writer_lock` exposed `MoveFileExW` returning Access Denied while the source temp inode was byte-range locked. Commit `6ea5e05a80835f6dfed0ccf1adab25191bb1ac71` releases that temp lock immediately around replacement and reacquires it before returning, while retaining the stable sidecar lock. This is a targeted platform correction, not yet a Windows durability PASS.
- Fresh exact-head CI for `6ea5e05a80835f6dfed0ccf1adab25191bb1ac71`: Architecture Gate passed; Rust runtime Linux/Windows, BACnet Worker Linux/Windows/fuzz, Rust-only Release Guard and the remaining worker matrices were still running at the last poll. No full CI PASS is claimed.
- The real C Worker crash/restart and COV crash-window tests are included in the Rust Supervisor and BACnet Worker CI paths; acceptance still requires exact-head Linux/Windows results.


## Consolidated single-line re-audit — 2026-12-20, HEAD d89272f80999a47508bd9572f107a552de458490

This section supersedes earlier statements in this file where they describe the COV RPC pump or server APDU registration as not yet present. The consolidated implementation is in PR #285; source PRs are provenance, not parallel implementation targets.

### Verified current wiring
- BACnet Worker startup installs the inbound File/Read/Write/RPM/ReadRange handlers through `avic_bacnet_server_file_service_register()` and inbound SubscribeCOV/SubscribeCOVProperty handlers through `avic_bacnet_server_cov_service_register()`.
- C Worker COV pump calls the Station lease RPC for claim/complete/fail, validates lease contents, transmits confirmed/unconfirmed COV Notification through the BACnet/IP datalink, and retains a settlement event until Station returns success.
- Rust UDS and Windows Named Pipe paths dispatch the COV delivery RPC into Station owner-thread claim/complete/fail operations with generation and Worker-epoch checks.
- Exact consolidated HEAD CI: BACnet/IP C Worker Linux + Windows and libFuzzer/ASan/UBSan PASS (workflow 50663373247); Rust Engineering API/Core/Host/Security and Station Runtime Linux + Windows PASS (workflow 50663373253); Architecture Gate, Rust-only Release Guard and HTML5 Engineering Tree PASS. These are CI results, not physical-peer acceptance.

### Settlement idempotency — implemented in the canonical line

The earlier statement that repeated terminal settlement was rejected is superseded by the implementation now present in this branch.

- `BacnetCovDeliveryQueue` stores a bounded terminal receipt ledger (maximum 4,096 delivery IDs) with the Station generation and the terminal outcome (`Complete` or `Failed`). The ledger is serialized with the queue snapshot and validated for key/order/generation consistency.
- A successful `complete()` or `return_failed()` records its terminal receipt in the same queue state mutation as the baseline/queue change.
- `StationRuntime::complete_bacnet_cov_delivery()` and `fail_bacnet_cov_delivery()` consult the receipt before attempting a live-lease mutation. A repeated same-outcome settlement in the same generation is idempotent; a conflicting outcome or stale generation is rejected.
- Unit coverage verifies serialization/recovery, generation scoping, duplicate Complete, duplicate Fail, Complete-vs-Fail conflict, and stale old delivery IDs after reissue. A compatibility test verifies that empty receipt fields do not change the legacy serialized snapshot encoding.
- Exact consolidated HEAD `bfe27240b6d3ddd522909d2eb30d619a9b587424`: Rust Supervisor Linux/Windows jobs, BACnet/IP C Worker Linux/Windows and sanitizer/fuzzer jobs, Worker Data Plane SDK, HTML5, Architecture Gate and Rust-only Release Guard all report PASS. This is CI evidence for that exact commit, not independent controller interoperability.

This closes the previously documented **terminal-settlement idempotency implementation gap** at the code, unit-test and recorded exact-commit CI levels; it does not close the live replacement-Worker, dropped-RPC-response or physical-peer acceptance items below.

### RPC response replay progress — 2026-12-24

- UDS now routes duplicate AppRequest1 and AppRequest2 replies through one bounded-cache replay helper. A UnixStream pair test injects a closed peer on the first reply write and verifies the cached AppResponse2 frame is readable on a retry connection with the original Worker ID, Station generation, sequence and correlation ID.
- Windows Named Pipe uses the matching replay helper for AppRequest1 and AppRequest2. Its unit test injects a failed first writer call and verifies the replayed frame metadata and payload.
- These tests cover transport-write failure at the cached-response helper boundary. They do **not** yet run a real C Worker against the production endpoint with Station committing the settlement and the response being dropped between the two processes. They do not prove cache recovery after endpoint restart.
- Exact-head CI for these changes is pending; no PASS is claimed here.

### Remaining COV acceptance
- Exercise the complete Station → Worker RPC → UDP peer → protocol response → Station durable settlement path, not only the C UDP loopback.
- Confirmed notification response matrix: SimpleACK, Error, Reject, Abort and TSM timeout, with exact Invoke-ID and delivery-ID correlation.
- Inject a dropped settlement RPC response and prove retry/idempotency across UDS and Windows Named Pipe; exercise a real replacement C Worker binding in the same live Station process. The real Worker crash-before-ACK/WAL recovery and Station-level replacement-binding/stale-binding tests are now present separately.
- Validate journal attachment through production deployment/lifecycle composition on both operating systems, including Windows ACL/owner verification, torn tail, complete-record corruption, disk-full, lock contention and compaction crash boundaries.
- Keep physical third-party controller interoperability separate from pinned-simulator evidence.
