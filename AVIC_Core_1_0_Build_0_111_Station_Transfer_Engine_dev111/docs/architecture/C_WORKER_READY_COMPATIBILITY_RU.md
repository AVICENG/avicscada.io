# C Workers — negotiated Supervisor READY and legacy Python IPC compatibility

Дата: 29.11.2026

## Problem found during collision audit

The existing BACnet, Modbus and MQTT C Workers are currently used by Python `NativeDriverWorker`, which expects the legacy `initialized` response and reads `worker_version`. Changing every Worker unconditionally to emit `ready` would break the current Python runtime before DriverManager migration to Rust Supervisor is complete.

## Negotiated contract

The C Workers now support two explicit modes on the same IPC v1 transport:

### Legacy Python mode

- First `initialize` request has no `handshake_version`.
- Worker returns the existing `initialized` response with `protocol`, `version` and `worker_version`.
- Existing Python `NativeDriverWorker` behavior remains unchanged.
- This mode is a migration compatibility path, not a Python fallback inside Rust Supervisor.

### Supervisor READY mode

- First `initialize` request contains `handshake_version: 1` and a catalog `driver_id`.
- Worker responds with correlated envelope kind `ready`.
- Payload is strict READY v1: `driver_id`, `package_version`, `ipc_contract_version`, `capabilities`.
- Unknown handshake versions and unsupported driver IDs return an error; they do not silently fall back to legacy mode.

## Worker identities and capabilities

| C Worker | Accepted driver_id | Package version | Capabilities |
|---|---|---|---|
| libmodbus C Worker | `modbus-tcp`, `modbus-rtu` | 0.1.0 | `point.read`, `diagnostics.read` |
| BACnet/IP C Worker | `bacnet-ip` | 0.1.0 | `point.read`, `diagnostics.read` |
| Paho MQTT C Worker | `mqtt` | 0.1.0 | `point.read`, `telemetry.subscribe`, `diagnostics.read` |

Capabilities are deliberately conservative and reflect current read-only behavior. No field-write capability is advertised.

## Tests

- Modbus native IPC test exercises Supervisor READY v1 and then clean shutdown; existing Modbus Python tests still exercise legacy initialize.
- BACnet IPC smoke test exercises both legacy initialize/configure/start/stop and a second process using READY v1.
- MQTT native test exercises READY v1; existing `NativeDriverWorker` tests continue to exercise legacy mode and reconnect behavior.
- Linux and Windows native build/test workflows remain the acceptance gates.

## Security and migration boundaries

- READY is sent only after the Worker has accepted the trusted launch scope and generation in the initialize envelope.
- Driver ID is checked against the driver's compiled supported set; Modbus accepts only its two catalog IDs.
- Package/executable hashes are still verified by the Rust Supervisor launch descriptor. They are not self-reported by C Worker.
- Legacy mode exists solely because Python DriverManager still owns these processes today. Once DriverManager is migrated and parity/E2E acceptance passes, remove Python process ownership and then remove legacy handshake mode in a separately tested change.
- Do not run the same Worker under both Python and Rust owners. The compatibility mode is wire compatibility, not permission for duplicate process owners.

## Not yet complete

This PR makes the C Workers READY-capable; it does not yet connect Python DriverManager to Rust Supervisor, automatically replay safe configuration after a restart, or provide the independent Supervisor service/control API.
