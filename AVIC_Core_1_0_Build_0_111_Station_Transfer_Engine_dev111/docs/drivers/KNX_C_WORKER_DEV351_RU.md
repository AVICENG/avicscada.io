# KNXnet/IP C Worker — DEV351 implementation record

**Статус:** IMPLEMENTATION IN PROGRESS; NOT PRODUCTION ACCEPTED  
**Дата:** 01.12.2026  
**Target:** Windows + Linux, isolated C process, Rust Supervisor lifecycle owner  
**Normative ADR:** `docs/architecture/ADR_PROTOCOL_DRIVERS_C_WORKERS_ONLY_RU.md`

## 1. Architecture gates (mandatory)

This worker is subject to the same C Worker gates as Modbus, BACnet and SNMP:
- C process only; no Python adapter, xknx, Python Adapter Host or fallback;
- Rust Supervisor exclusively owns process start/stop/watchdog/restart/fencing;
- Station Runtime is the only telemetry/command authority;
- no Supervisor hot-path telemetry proxy;
- authenticated, bounded, versioned Worker IPC; session/Worker/Driver Instance/Artifact/Generation/Epoch fencing;
- telemetry ACK semantics remain the existing Worker Data Plane contract; no ACK is interpreted as physical readback;
- bounded queues, fairness, backpressure, sequence/duplicate/stale-frame protection;
- Windows and Linux build/test, malformed-frame tests, fault injection and soak acceptance.

A PR may not mark a KNX feature implemented/tested/accepted without executable tests for that feature and its target platforms.

## 2. Product protocol scope

Only KNXnet/IP:
- Tunneling over UDP;
- Routing/Multicast over UDP using default multicast 224.0.23.12 and port 3671;
- cEMI L_Data frames;
- group address encoding/decoding;
- GroupValueRead/Response/Write APCI;
- explicit supported DPT codecs.

Explicitly excluded: USB, UART, TPUART, serial KNX TP, knxd, KNX IP Secure and KNX Data Secure in the initial product scope.

## 3. Current code slice

Created `native-workers/knx-c-worker`:
- `src/knxnetip_codec.h/.c`: KNXnet/IP header validation/encoding, cEMI L_Data frame parsing, group-address parsing/packing, DPT 1.001, 5.001 (0–100% engineering scaling), 9.001 and 14.000 codecs; GroupValueRead/Write cEMI and Tunneling Request frame builders; ACK-aware tunnel send primitive that fences the session on ambiguous timeout and never retries a physical write automatically.
- `src/main.c`: standalone C process with framed AVIC driver IPC v1 envelope, strict Worker/Station/Driver Instance/Artifact/Generation/Session/Epoch/Control Revision scope, Supervisor READY v1 handshake, heartbeat response, routing multicast UDP socket join, bounded poll, KNXnet/IP Routing Indication and cEMI decoding.
- `tests/test_knxnetip_codec.c`: header/cEMI malformed-frame cases, group-address, DPT codec tests.
- `CMakeLists.txt`: C11 executable/library, strict compiler warnings and sanitizer option.
- `.github/workflows/knx-c-worker-ci.yml`: Linux + Windows UCRT64 build/test and Linux ASan/UBSan.

## 4. Wire-format invariants covered by the C codec

- KNXnet/IP tunneling connection request carries HPAI followed by CRI; connect response validates HPAI and CRD and retains the gateway-assigned individual address.
- Tunneling Request and ACK include the 4-byte connection header with the leading structure-length byte; channel, sequence, reserved and status fields are validated at their correct offsets.
- Connection State and Disconnect requests carry channel/reserved before HPAI.
- APCI service extraction uses the 4-bit GroupValueRead/Response/Write service field (0/1/2), not the raw shifted APDU bits.
- A tunnel data endpoint advertised by a gateway must resolve to the configured gateway host; endpoint redirection is rejected.
- Duplicate incoming tunnel sequence is ACKed but never republished. Incoming telegrams arriving during keepalive are held in a bounded eight-frame queue and delivered by the next poll.
- Outbound tunnel send primitive distinguishes ACKED, protocol NACK, local I/O error and TIMEOUT_UNCERTAIN. An ambiguous timeout fences the session and is never automatically retried; a tunneling ACK is not a physical device readback.

## 5. Explicit implementation limits — do not overclaim

The first executable slice is routing receive/parse only. It is not the complete KNX driver:
- KNXnet/IP Tunneling CONNECT_REQUEST/RESPONSE, data endpoint negotiation, Tunneling Request/ACK, sequence handling and DISCONNECT are implemented. DEV352 adds bounded reconnect after failed Connection State keepalive: the stale channel is closed, retries use exponential backoff from 500 ms up to 30 s, and a successful reconnect receives a new channel and resets its receive-sequence window. Server-side lease recovery, long-duration reconnect soak and hardware gateway recovery remain outstanding.
- cEMI GroupValueRead/GroupValueWrite and Tunneling Request encoding primitives exist, but outbound request dispatch and physical GroupValueWrite execution are not connected to Station Runtime Command Engine; all field writes remain disabled in the Worker process until Station Runtime Command Engine integration. The low-level send primitive returns ACKED/NACK/IO_ERROR/TIMEOUT_UNCERTAIN; transport ACK is not a physical readback and TIMEOUT_UNCERTAIN is never retried automatically.
- Station Runtime authenticated UDS/Windows Named Pipe Data Plane client is not wired into this executable; the current framed stdin/stdout path is a development control harness, not production telemetry transport.
- No Supervisor launch manifest/READY process identity verification is wired to this executable yet.
- No DriverManager C Worker registration or command ownership integration is enabled.
- DPT codecs are a small explicit initial set, not full DPT catalogue support.
- No hardware KNX/IP router or actuator interoperability test has been performed; the tunnel simulator is protocol-level local acceptance only.
- No KNX Secure support is implemented or claimed.

The catalog must remain fail-closed: `runtime_start_supported=false` and `c_engine_available=false` until full Supervisor/Station Runtime IPC integration and acceptance.

## 6. Required next implementation slices

1. Complete routing telegram decode, DPT dispatch, source/quality/timestamp and bounded telemetry batching.
2. Complete KNX tunnel resilience: server lease recovery, channel re-establishment under router restart, reconnect jitter policy, long-duration soak and failure-injection across Windows/Linux.
3. Implement GroupValueRead and supported GroupValueWrite only through Station Runtime Command Engine, with transport/protocol ACK and readback kept separate.
4. Replace stdin/stdout production data path with common authenticated C Worker UDS + Windows Named Pipe clients; no Supervisor hot-path proxy.
5. Add Rust Supervisor native package registration, process identity pinning, READY handshake, lease/session/Epoch/Generation fencing, restart quarantine and graceful stop.
6. Extend routing/tunneling acceptance with multicast flood/queue saturation, malformed/out-of-order sequence storms, router reboot and lease-expiry fault injection, command uncertainty tests, Windows/Linux acceptance and long-duration soak.
7. Enable DriverManager only after all preceding gates are green; remove legacy Python files after consumer audit.

## 7. Status vocabulary

- SPECIFIED: normative scope and gates recorded.
- IMPLEMENTED: code exists for the explicitly named slice.
- TESTED: automated test ran successfully on named commit/platform.
- ACCEPTED: complete acceptance, including IPC, Supervisor, Station Runtime, failure recovery and field interoperability.

At this commit, the codec, Routing receive, and initial Tunneling receive/control-harness slices are IMPLEMENTED in source. TESTED/ACCEPTED status must be taken exclusively from exact-HEAD CI and subsequent integration evidence.


## DEV352 — bounded KNX tunneling reconnect

- Added monotonic-time reconnect scheduling to the C Worker. A failed explicit or periodic Connection State keepalive closes the stale tunnel and schedules a bounded retry.
- Exponential backoff starts at 500 ms and caps at 30 s; no unbounded retry queue or disk persistence is introduced.
- A successful reconnect obtains a new KNX channel, resets the receive-sequence window and resumes telemetry only on the new channel.
- Field writes remain disabled; reconnect never replays commands or telegram writes.
- `knx_c_worker_tunnel_smoke.py` now drops a keepalive response, verifies the bounded wait, observes a second CONNECT_REQUEST/RESPONSE, and confirms telemetry resumes with a fresh channel sequence.
- Status: implementation committed; TESTED/ACCEPTED depends on exact-head Linux + Windows CI and later router hardware soak.
