# BACnet Niagara bytecode contracts: MS/TP, History Import, Polling

Status: source-derived implementation contract. This document records behavior inspected from `niagara.zip`, specifically `bacnet-rt.jar` and `bacnet-wb.jar`. It is not a claim that AVIC already implements every item.

## Source classes inspected

Runtime:
- `com.tridium.bacnet.stack.link.mstp.BBacnetMstpLinkLayer`
- `com.tridium.bacnet.history.BBacnetHistoryImport`
- `com.tridium.bacnet.stack.BBacnetPoll`
- `com.tridium.bacnet.stack.BBacnetMultiPoll`
- `com.tridium.bacnet.stack.BBacnetPollOrder`
- `com.tridium.bacnet.stack.poll.BBacnetBalancedPollOrder`
- `com.tridium.bacnet.job.BBacnetDiscoverDevicesJob`
- `com.tridium.bacnet.job.BBacnetDiscoverPointsJob`

Workbench:
- `com.tridium.bacnet.ui.device.BBacnetDeviceManager`
- `com.tridium.bacnet.ui.point.BBacnetPointManager`
- `com.tridium.bacnet.ui.history.BBacnetHistoryImportManager`
- `com.tridium.bacnet.ui.schedule.BBacnetScheduleImportManager`
- `com.tridium.bacnet.ui.schedule.BBacnetScheduleExportManager`

## 1. MS/TP is a BACnet Link Layer, not a separate device manager

`BBacnetMstpLinkLayer` extends `BBacnetLinkLayer` and implements `MstpListener`. It is part of the shared BACnet network stack. The Niagara Workbench has one BACnet Device Manager and one BACnet Point Manager; transport selection belongs below them in the network/link layer.

The MS/TP link configuration surface is:
- `portName`
- `mstpTrunk`
- `baudRate`
- `mstpAddress`
- `maxMaster`
- `maxInfoFrames`
- `supportExtendedFrames`
- `usageTimeout`

It exposes a `resetCounters` action and platform-service access. The runtime keeps a platform handle and a `commStarted` state.

### Lifecycle and property-change behavior observed in bytecode

- `started()` first invokes the base BACnet link-layer start and then selects a trunk-specific logger.
- `stopped()` invokes the base stop and releases the allocated trunk slot.
- When the component is running, changing `portName` stops and restarts link communication if the BACnet network port is enabled.
- Changing `mstpTrunk` updates the trunk-specific logger and similarly restarts link communication when enabled.
- Changing `baudRate`, `mstpAddress`, `maxMaster`, and `maxInfoFrames` updates the corresponding setting on the platform service using the current platform handle, when communication is started.
- Link communication start/stop is implemented by dedicated `linkCommStart()` and `linkCommStop()` methods; it is not equivalent to starting/stopping the entire BACnet network component.
- The link layer supplies MAC address and maximum accepted APDU length to the shared stack.
- Outbound network requests pass through `sendRequest(byte[], NetworkPdu)`; inbound platform frames arrive through `receiveFrame(byte, byte[], boolean)`.

### Platform serial service and link-layer handoff observed in Niagara bytecode

The bytecode shows that Niagara does not let the BACnet link layer independently open an arbitrary OS serial path. `BBacnetMstpLinkLayer.linkCommStart()` performs this sequence:

1. Load the BACnet MS/TP platform-service properties.
2. Resolve the Niagara `BISerialService` and wait for its properties to be loaded.
3. Resolve the configured `portName` as a serial-service child component.
4. Read that port component's `osPortName`; this is the platform-native device name passed to the platform service.
5. Call `BBacnetMstpPlatformService.startDriver()` with a trunk-specific endpoint (`/dev/mstp<trunk>`), OS port name, baud-rate ordinal, local MS/TP address, `maxMaster`, `maxInfoFrames`, and the link layer as `MstpListener`. The returned integer is retained as the communication handle.
6. Apply `usageTimeout` through `setParameter(handle, ...), mark the BACnet network port OK, then set `commStarted=true`.
7. Stop through `stopDriver(handle)`; clear the listener-side handle and port component reference.

The listener/callback contract is also explicit:
- Outbound `sendRequest(byte[], NetworkPdu)` serializes the NetworkPdu network bytes, then calls the platform service `sendFrame(handle, destination, payload, expectingReply)`. The destination is derived from the first byte of the supplied MAC address; empty/null MAC is treated as broadcast/no destination.
- Inbound `receiveFrame(byte, byte[], boolean)` supplies source MAC and received NPDU bytes to the shared BACnet link-layer `rcvIndication(...)` path, rather than implementing a separate device/point pipeline.
- `getMacAddress()` returns the configured local MS/TP address. Maximum accepted APDU is 480 bytes normally and 1476 bytes when extended frames are enabled.
- While communication is active, baud rate, local address, max-master, and max-info-frames changes are sent to the platform service using the existing handle. Port-name or trunk changes stop and restart the link when the BACnet network port is enabled.
- The class keeps a platform communication handle and a `commStarted` flag; the link-layer lifecycle is distinct from the parent BACnet network component lifecycle.

### AVIC translation of Niagara's ownership model

Niagara's platform service is the serial-port/platform boundary; `BBacnetMstpLinkLayer` owns BACnet link configuration and translates stack traffic to/from platform callbacks. AVIC must preserve this separation but strengthen ownership:

- Rust Supervisor is the only component that acquires and owns the OS serial lease. It resolves the configured logical port and passes the already-open inherited descriptor/handle plus a fenced lease/session identity to the BACnet C Worker.
- The C Worker must not call `open()`, enumerate arbitrary ports, or start a second independent serial service. Its MS/TP platform adapter consumes only the inherited descriptor.
- The C Worker adapter is the Niagara-equivalent of `BBacnetMstpPlatformService`: start/configure, send frame, deliver received frame callback, apply supported live parameters, stop/release. The descriptor itself remains Supervisor-owned; worker stop must not close a descriptor it does not own.
- Rust remains the owner of logical BACnet NetworkPort state, enabled/fault/ok status, configuration validation, licensing, audit, and restart orchestration. C reports typed transport/link outcomes; it does not own engineering state.
- `/dev/mstp<trunk>` is an internal Niagara platform-service endpoint name, not a physical UART path to copy into AVIC. AVIC should use its lease/session identity and avoid introducing a second router/daemon.

### AVIC implementation contract

1. Keep one BACnet network, Device Manager, Point Manager, discovery pipeline, poll scheduler, and object model for IP and MS/TP.
2. Model MS/TP as a configured link/port owned by the BACnet network. The port carries the Niagara properties above plus AVIC-specific explicit serial direction-control configuration.
3. Rust Supervisor owns the exclusive serial-port lease and passes an already-open inherited descriptor/handle to the C BACnet Worker. The C worker must not independently discover or open arbitrary host ports.
4. C worker lifecycle must implement prepare/configure/start/stop/fault and acknowledge each transition to Rust. Never announce READY/RUNNING before the serial port, BACnet MS/TP link state machine, and receive/transmit path are actually active.
5. The receive path must deliver complete validated MS/TP frames to the shared BACnet stack adapter; the transmit path must serialize stack frames through the MS/TP state machine and serial HAL. Partial writes, timeouts, framing errors, token loss, and port removal must be explicit fault/counter events.
6. Changing port or trunk while active must use a controlled stop/release/reconfigure/start sequence. Other mutable MS/TP settings should update the live platform/link state only where the underlying stack supports it; otherwise restart safely.
7. Do not create a second MS/TP Device Manager or duplicate BACnet device/point identity by transport.

### Current AVIC gap recorded during repository inspection

The current `native-workers/bacnet-mstp-c-worker/src/main.c` validates the inherited serial handle but deliberately exits with status 78. Its comment identifies the missing Supervisor lifecycle IPC, shared BACnet stack/APDU adapter, and RX/FSM/TX pump. The existing serial HAL has handle validation, UART configuration, read/write and drain primitives, but these primitives alone do not constitute an operational MS/TP link layer.

## 2. Niagara History Import: exact request selection and continuation behavior

`BBacnetHistoryImport.importHistoryData()` performs ReadRange against TrendLog `Log_Buffer` property identifier 131.

Observed request selection:
- Default range mode is sequence-number range (BACnet Range By Sequence Number).
- If `alwaysRequestByReferenceTime` is true, Niagara selects Range By Time (range selector value 7).
- If the remote Device Protocol Revision is below 3, Niagara selects Range By Position (selector value 4).
- Otherwise it calls `determineNextIndex()` to find the next sequence index.
- `maxRecordsPerRequest=0` is normalized to 10.
- If the first sequence index cannot be determined (negative result), import completes without issuing ReadRange.

Observed fallback and page processing:
- A BACnet Reject with reason 6 switches the import setting `alwaysRequestByReferenceTime` to true and retries using the time-reference selector.
- A null ReadRange response ends the import attempt.
- An ACK identical to the immediately preceding ACK is detected as a duplicate response/possible loop and terminates continuation.
- Empty or absent item data ends continuation.
- Continuation remains active when `MoreItems` is true OR `IncludesLastItem` is false.
- The first sequence number is taken from the ACK. If the ACK reports -1, Niagara derives the next sequence from the last processed sequence using its TrendLog sequence increment helper.
- Log records are decoded from the ACK item data into BACnet LogRecord values.

### AVIC implementation contract

1. Persist the per-object `alwaysRequestByReferenceTime` fallback choice in the engineering model/archive configuration; do not make it an ephemeral local variable.
2. Select sequence mode only when the device revision and available metadata support it. For protocol revision below 3, implement the Niagara position-based selector rather than treating it as sequence mode.
3. On Reject reason 6, persist the reference-time fallback and retry using the reference-time cursor.
4. Validate every ReadRange ACK completely: expected object identity, ACK decode length, item count/data bounds, timestamps, sequence continuity, MoreItems and IncludesLastItem semantics.
5. Detect repeated ACK/page responses and fail closed rather than looping indefinitely.
6. Resume after restart using durable per-object cursor state, while retaining idempotent physical-sample identity across Runtime generations.
7. Preserve the existing AVIC stronger safety rule: collect and validate the full page/import transaction before durable append; generation changes abort the staged import.

### Current AVIC gaps

- The Rust importer already implements sequence metadata reads, reference-time fallback support, continuation checks, duplicate detection, and durable archive recovery.
- Persistent per-object storage of `alwaysRequestByReferenceTime` is still missing.
- Legacy Protocol Revision below 3 Range By Position remains unimplemented.
- The current API restart/recovery test uses a deterministic fake Supervisor response; it is not yet a physical BACnet simulator → API → C Worker → archive restart E2E test.
- Windows durable archive remains fail-closed pending trusted Host identity and handle-based ACL enforcement. Do not weaken this gate to make a test pass.

## 3. PollScheduler is shared by BACnet transports

`BBacnetPoll` extends Niagara's abstract poll service and runs a scheduler thread. Its public configuration includes three frequency buckets:
- Fast
- Normal
- Slow

It also exposes scheduler statistics, queue rebuild, and immediate-poll actions. The bytecode confirms separate DIBS/immediate work and periodic bucket queues, plus PollList redistribution/repacking helpers. PollList is the scheduling unit; it is not a separate scheduler per BACnet transport.

Other runtime classes confirm separate poll-order strategies, including balanced network ordering, and a multi-poll service with configurable worker count.

### AVIC implementation contract

1. Keep a single Rust-owned BACnet scheduler for devices reached over IP and MS/TP.
2. Maintain fast/normal/slow buckets, immediate/DIBS work, fair PollList selection, bounded concurrency, and observable scheduler statistics.
3. Keep PollList grouping and APDU payload sizing in the Rust policy/control plane; C remains the BACnet protocol/transport worker.
4. Preserve per-point tuning frequency and per-device batch limits. When a batch fails, split/retry according to typed failure policy; do not silently discard individual point failures.
5. Scheduler output must be routed to the currently fenced worker session and the correct BACnet network/link port. Generation/epoch and worker-session identity must be validated before dispatch.

### Current AVIC gap

The Rust Station Runtime can produce due BACnet PollLists, and Host Control has an adapter for retrieving them. The Host Control owner loop does not yet consume that outbox and dispatch batches to the active BACnet Worker. Therefore periodic end-to-end BACnet polling is not complete and must not be reported as implemented.

## 4. Workbench manager contract

The Niagara Workbench class hierarchy confirms:
- BACnet Device Manager derives from the generic driver Device Manager.
- BACnet Point Manager derives from the generic driver Point Manager.
- BACnet History Import, Schedule Import, and Schedule Export are manager workflows, not independent protocol stacks.

The BACnet Point Manager columns observed in the class include:
Path, Name, Type, Value, Object ID, Property, Index, Tuning, ASN Type, Read Status, Write Status, Device Facets, Facets, Conversion, Enabled, Read Value, Write Value, Fault Cause.

AVIC should preserve these manager responsibilities and visible engineering fields in its Rust-owned manager contracts and HTML5 Workbench UI. UI actions must route through authenticated Rust APIs and audited commands; no UI-only fake state.

## 5. Work sequence (BACnet only)

1. Complete the common BACnet network/link abstraction and MS/TP C Worker lifecycle + RX/FSM/TX integration.
2. Wire Rust PollScheduler outbox consumption to the fenced active BACnet Worker.
3. Implement persisted per-object History Import mode and legacy revision<3 Range By Position.
4. Add physical simulator-backed API-to-archive restart/resume coverage.
5. Implement Windows History Archive only after trusted Host identity, open-handle ACL validation, reparse-point protection, exclusive locking, and durable flush semantics are implemented and tested.

No Modbus, KNX, HTML5-wide, or unrelated driver work is included in this task.


## AVIC MS/TP Platform Service adapter (2026-12-16)

The Niagara `BBacnetMstpLinkLayer` lifecycle is now represented by a lease-bound C adapter in `native-workers/bacnet-mstp-c-worker/src/mstp_platform_service.{h,c}`.

- `start()` requires a pre-existing inherited serial handle, a non-zero runtime generation, and a valid Niagara-derived MS/TP configuration. It configures the supplied handle through the serial HAL; it never opens or duplicates a device.
- `send_frame()` validates the complete encoded MS/TP frame (including CRC/length) before passing it to the bounded HAL write-and-drain operation.
- `poll_rx()` performs one bounded 256-byte read and incrementally feeds the RX parser. A decoded frame is delivered synchronously with the session generation attached.
- `reconfigure()` applies same-port changes in place. A serial-port identity change is rejected and requires stop/start, matching Niagara's stop/restart behavior for port changes.
- `stop()` invalidates the session and parser state but does not close the handle; Supervisor remains the sole physical-port owner.
- Every send, receive poll, reconfigure and stop is fenced by the current generation. I/O failures fault the service and prevent further operations until it is stopped.

The adapter exposes injectable I/O callbacks for deterministic tests; production defaults call `avic_mstp_serial_configure_inherited`, `avic_mstp_serial_read` and `avic_mstp_serial_write_frame`.

**Current boundary / not yet complete:** this is the Niagara-like Platform Service and leased-serial transport adapter, not yet the full BACnet stack/APDU integration. The receive callback currently emits validated MS/TP frames to its caller; it does not yet invoke the BACnet NPDU indication path. The adapter is not yet started by `main.c`, because Supervisor lifecycle IPC/session authentication and the stack-facing queue/APDU bridge remain outstanding. Therefore `main.c` remains fail-closed and the worker is not operational. No physical UART, BACnet simulator or current-head CI pass is claimed by this increment.

Tests added: `avic_bacnet_mstp_platform_service_tests` exercises generation fencing, leased-handle configure/send/read, frame callback delivery, same-port reconfigure, port-change rejection, stop/restart callback retention and fail-closed TX error handling.


### MS/TP MAC address correction

The adapter increment also corrected an address-range defect found during review of the new service: MS/TP unicast MAC addresses 0..127 are master addresses; 128..254 are slave-only addresses; 255 is broadcast and is never a source address. The frame codec now accepts slave source/destination addresses for data/test frames while keeping Token, Poll-For-Master, Reply-To-Poll and Reply-Postponed control frames restricted to master addresses. The master FSM accepts slave-addressed data frames and rejects slave addresses on master-only control frames. Regression coverage was updated in `test_mstp_frame.c` and `test_mstp_fsm.c`.

This corrects the former blanket 0..127 validation; it does **not** claim that AVIC's separate slave-node state machine/runtime is implemented yet.


## Niagara ZIP bytecode review: MS/TP integration decision (2026-12-16)

The actual `niagara.zip` was reopened and both `bacnet-rt.jar` and `bacnet-wb.jar` were inspected with private class/method signatures and bytecode. Relevant classes confirmed:

- `com.tridium.bacnet.stack.link.BBacnetLinkLayer`
- `com.tridium.bacnet.stack.link.mstp.BBacnetMstpLinkLayer`
- `com.tridium.bacnet.stack.BBacnetPoll`, `BBacnetMultiPoll`, `BBacnetPollOrder`
- `com.tridium.bacnet.ui.device.BBacnetDeviceManager`
- `com.tridium.bacnet.ui.point.BBacnetPointManager`
- `com.tridium.bacnet.ui.history.BBacnetHistoryImportManager`

### What Niagara actually does

1. **One generic link-layer lifecycle.** `BBacnetLinkLayer` owns idempotent `linkInit → linkStart → linkStop → linkCleanup`, tracks initialized/started flags, caps local APDU capability against the link layer, and dispatches received indications to registered link listeners. MS/TP is a subclass, not a second BACnet network/device manager.
2. **MS/TP is a transport adapter over a platform service.** `BBacnetMstpLinkLayer.linkCommStart()` resolves the configured serial-service component and OS port identity, then calls `BBacnetMstpPlatformService.startDriver(..., listener)`; the returned handle identifies the active driver session. It sets usage-timeout on that session and marks the BACnet Network Port healthy only after successful start. `linkCommStop()` stops that handle, clears the port component reference and invalidates the handle.
3. **Runtime property changes are classified.** Changing the serial port or trunk stops and restarts communication (when enabled). Baud rate, station MAC, Max_Master and Max_Info_Frames are applied to the already-running platform session by handle. Extended-frame capability updates the local BACnet device APDU limit. A failed operation faults the Network Port.
4. **The link layer owns NPDU adaptation, not MAC scheduling.** `sendRequest()` serializes `NetworkPdu` network bytes, derives destination and data-expecting-reply, rejects a send addressed to its own MAC, then submits the NPDU and flags to the platform service. `receiveFrame()` wraps the received NPDU and passes it to `rcvIndication()`; the generic link layer fans it out to listeners. This is the seam between link/network semantics and platform MAC/serial implementation.
5. **Device and point managers are common BACnet managers.** The Workbench Device Manager is a generic `BDeviceManager` specialization bound to the BACnet network; Point Manager is a generic `BPointManager` specialization with BACnet columns. Neither is MS/TP-specific. History Import is likewise a manager specialization over a device extension.
6. **Polling is a shared service.** `BBacnetPoll` owns DIBS plus Fast/Normal/Slow buckets and statistics; `BBacnetMultiPoll` adds worker threads and bounded DIBS concurrency; balanced poll ordering redistributes lists by BACnet network. The transport does not own its own point poll scheduler.

The ZIP does not contain the implementation of `com.tridium.platMstp.BBacnetMstpPlatformService`; only its contract is visible through bytecode call sites. Do not claim to have ported its native internals.

### AVIC implementation decision

- Preserve the same split: Rust BACnet Network/Device/Point managers and Network Port state; C MS/TP platform adapter is only the transport/MAC boundary; Supervisor owns the UART lease and session generation.
- The AVIC adapter must expose the same lifecycle/property operations and a listener/NPDU indication seam. Keep serial-port identity changes as stop/revoke/reacquire/start; allow in-place baud/address/Max_Master/Max_Info_Frames updates only through the active generation.
- Use the pinned upstream BACnet Stack's `dlmstp`/MS/TP MAC and NPDU queue as the single production authority for token passing, reply timing, PFM scans, retries and frame queues. Do **not** run the separate AVIC `mstp_fsm` as a second live MAC state machine in parallel; it may remain a unit-test/reference implementation until parity tests prove it can replace the upstream engine. Two MAC authorities on one trunk are unsafe.
- Do not call upstream stock Linux `RS485_Initialize` or `RS485_Cleanup`: they open and close the device path themselves and violate Supervisor's single-owner lease. Adapt the upstream platform callbacks to the inherited handle and HAL, and ensure the build excludes or never calls the stock direct-open platform path.
- Keep `main.c` fail-closed until Supervisor IPC, lease/generation authentication, upstream stack initialization, NPDU enqueue/dequeue, bounded RX/TX service loop, timer cadence, orderly stop/revoke and deterministic integration tests all exist.

This bytecode-derived review supersedes assumptions that the Niagara platform service is itself just a raw serial read/write wrapper: the visible contract includes session start/stop, runtime reconfiguration, NPDU submission and receive indication.


## Superseding decision: remove the duplicate AVIC MS/TP MAC path (2026-12-16)

**This section supersedes earlier implementation notes in this document that describe `avic_mstp_fsm`, `avic_mstp_mac`, `avic_mstp_rx_fsm_bridge`, `avic_mstp_tx_action`, `avic_mstp_clock`, `avic_mstp_rx_parser`, `avic_mstp_frame` or `avic_mstp_platform_service` as components to integrate into the production MS/TP worker. Those components have been deleted from the active branch and must not be recreated as a second protocol engine.**

Reason: the Niagara bytecode shows the MS/TP Link Layer delegates to a platform driver session and submits/receives NPDU; it does not define a second AVIC MAC. The pinned upstream BACnet Stack already owns MS/TP frame parsing/encoding, token MAC state machine, PFM scans, retries, timing, and NPDU data-link queue. Reimplementing those pieces in parallel creates two competing MAC authorities and risks duplicate token ownership and inconsistent timer behavior.

### Active MS/TP worker source set

Retained:
- `src/mstp_config.{h,c}`: AVIC configuration validation.
- `src/mstp_serial_hal.{h,c}`: inherited Supervisor handle validation, UART configuration, bounded read/write/drain primitives.
- `src/main.c`: fail-closed executable entry point; no RUNNING announcement until integration is complete.
- Configuration and serial HAL unit tests.

Deleted from the active branch:
- AVIC MAC timing/state modules (`mstp_mac`, `mstp_fsm`, `mstp_clock`).
- AVIC raw MS/TP frame codec/parser (`mstp_frame`, `mstp_rx_parser`).
- AVIC RX-to-MAC bridge and TX action encoder (`mstp_rx_fsm_bridge`, `mstp_tx_action`).
- AVIC raw-frame platform service and its tests (`mstp_platform_service`).

### Non-duplication rule

The production data path must be:

`Rust Supervisor lease/session → AVIC inherited-handle port adapter → upstream BACnet Stack dlmstp/MSTP → NPDU indication/queue → Rust BACnet Network`

Upstream stock port functions that open/close a serial path directly (including standard `RS485_Initialize`/`RS485_Cleanup`) must not be used. The AVIC adapter must bind upstream port callbacks to the inherited handle and HAL while preserving Supervisor as the only port owner.

Do not restore the deleted AVIC FSM, codec, parser, bridge, or action encoder. If upstream stack behavior needs adaptation, add it at the narrow inherited-handle callback/NPDU boundary and test it against upstream behavior and Niagara contracts—not as another MAC implementation.

**Completion status:** duplicate implementation removed; production inherited-handle `dlmstp` adapter, Supervisor lifecycle IPC, NPDU bridge, bounded service loop and simulator-backed integration tests remain outstanding. `main.c` intentionally stays fail-closed.


## Upstream generic dlmstp adapter implementation (2026-12-16)

The worker build now selects the pinned stack's generic single-thread `src/bacnet/datalink/dlmstp.c` implementation and excludes platform `ports/linux|win32/{dlmstp,rs485}.c` sources. Those stock platform ports create their own threads, open a configured serial path and close it during cleanup; they violate the Supervisor single-owner descriptor lease and must not be linked into this worker.

Added:
- `native-workers/bacnet-mstp-c-worker/src/mstp_dlmstp_port.{h,c}`
- `tests/test_mstp_dlmstp_port.c`

The adapter owns the upstream `mstp_port_struct_t`, `dlmstp_user_data_t`, and `dlmstp_rs485_driver` objects. It supplies the stack's byte-oriented `read` callback (including non-consuming `read(NULL)` availability check), bounded send callback, transmit-state callback, baud callbacks and monotonic silence timer. The serial HAL now exposes bounded byte-span `write_all`; it no longer includes or calls the deleted AVIC frame codec. Linux reads poll with zero timeout before reading, so the stack's 1-ms polling loop cannot block waiting for a byte.

The public adapter API carries a nonzero runtime generation on start, poll, send, reconfigure and stop; stale generations are rejected. Port identity changes are rejected for stop/revoke/reacquire/start. Sends to the local station MAC are rejected, matching Niagara `BBacnetMstpLinkLayer.sendRequest()` behavior. The inherited descriptor is never closed by the adapter.

**Remaining integration gates:** this is a link-layer adapter library, not yet an operational Worker. The Supervisor lifecycle IPC must authenticate the generation/lease before calling start; a bounded service loop must call `dlmstp_receive()` at least every 1 ms (no more than 5 ms jitter), forward received NPDUs to the Rust-owned BACnet Network, and drain Rust-authorized NPDU sends into `dlmstp_send_pdu()`. `main.c` therefore remains fail-closed. Current adapter tests cover invalid/inactive calls only; no pseudo-terminal, simulator, real UART, or full lifecycle test is claimed.
