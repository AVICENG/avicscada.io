# BACnet Schedule and History Export — Niagara-derived AVIC contract

## Niagara archive evidence

The supplied Niagara 4.7 BACnet inventory names the following distinct runtime and Workbench surfaces:

- `BacnetScheduleDescriptor` and `BBacnetScheduleExportManager`.
- `BBacnetNiagaraLogExportManager`, separate from `BBacnetFileExportManager`.
- `BBacnetHistoryImportManager` and `BBacnetTrendMultipleView`.
- Runtime `BacnetSchedule`, `BacnetTrendLog`, and `BacnetTrendLogMultiple` families.

The inventory establishes type families and manager separation, not the complete property semantics of their bytecode. The AVIC contracts below are native engineering abstractions; they do not claim byte-for-byte Niagara parity.

## AVIC implementation

Implemented in `rust/avic-engineering-core/src/bacnet_server_resources.rs`:

### Schedule export

- Dedicated `BacnetScheduleExportDescriptor` and versioned `BacnetScheduleExportTable`; schedules are not represented as point descriptors.
- BACnet Schedule object type 17 and stable Niagara-style descriptor slot `schedule_<instance>`, separate from BACnet `Object_Name`.
- Explicit source mode (`StationSchedule` or `DeviceSchedule`), data type, Station resource identity and generation.
- Validation for instance range, object name, folder ID, revision, schedule binding and invalid Station schedule data type.
- Atomic insertion, duplicate object-instance/name rejection, validated deletion and JSON round-trip tests.

### Niagara history / BACnet Trend Log export

- Dedicated `BacnetHistoryExportDescriptor` and versioned `BacnetHistoryExportTable`, separate from BACnet File descriptors and point descriptors.
- Distinct BACnet Trend Log (object type 20) and Trend Log Multiple (object type 27) object families and descriptor slot names.
- One or more stable Station History bindings with generation fencing.
- Explicit record shape, bounded buffer capacity, enable/stop-when-full policy, folder association and property revision.
- Shape validation prevents a single Trend Log from using the multiple-value record mode or a Trend Log Multiple from using the single-value record mode.
- Duplicate binding, object ID, object name, invalid capacity and stale binding rejection.
- JSON-safe string map keys preserve stable object type/instance identity.

## Authority and protocol boundary

Rust Engineering Core owns descriptors, validation, stable Station references and generation checks. The Station History service remains authoritative for history records, retention and timestamps. The BACnet C Worker is limited to protocol encoding/decoding and network I/O; it does not own Station history storage or authorize engineering changes.

The new descriptors are not yet wired to:
- BACnet Schedule ReadProperty/WriteProperty services or schedule command execution.
- Trend Log / Trend Log Multiple record retrieval, buffer properties, logging lifecycle or notifications.
- Rust Station command authorization, durable Station transaction and audit journal.
- BACnet APDU dispatch, simulator interoperability or the Niagara-equivalent HTML manager screens.

Therefore this is a substantial engineering-model transfer, not a claim that BACnet Schedule/History wire services are complete.
