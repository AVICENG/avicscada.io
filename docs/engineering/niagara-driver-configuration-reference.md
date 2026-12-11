# AVIC Driver Configuration Reference — Niagara Workbench model

**Purpose:** field-by-field engineering reference for implementing and testing AVIC Network, Driver, Device and Point managers.
**Status:** researched configuration reference; not a claim that every field or command is already implemented.
**Reference baseline:** Niagara 5 Workbench interaction model. Driver parameter semantics below are cross-checked against available Tridium driver guides and Niagara integrator documentation. Where a source is NiagaraAX/Niagara 4, its exact labels/defaults are NOT assumed to be Niagara 5 defaults; verify against the installed Niagara 5 driver/module version before treating a value as normative.

## 1. Non-negotiable UI rule

Every visible cell, field, menu item, toolbar action and dialog must have:
1. a stable canonical identity;
2. a defined source (configured model, observed discovery evidence, or Runtime);
3. a value type, unit/format, null/unknown representation and freshness;
4. read/write classification and required permission;
5. a real action/API contract, or a disabled state with a specific reason;
6. validation, error, progress and audit behavior where applicable.

Do not invent values when the driver/API does not provide them. Distinguish configured value, observed value, effective Runtime value, stale value and pending edit. A successful command enqueue is not proof of device write; show independent readback and Quality.

## 2. Niagara Workbench interaction model

The Niagara 5 developer presentation demonstrates a BACnet Device Manager with a toolbar, Database table, object count and separate Discover, Cancel, Add, Match, Who Has, TSynch and DeviceID actions. This is the reference for separating discovery from commissioning actions; do not merge these into one generic button.

For AVIC:
- Navigator row context menu opens the relevant manager/property sheet.
- Manager toolbar actions are capability- and authorization-gated.
- Tables support sort/filter/selection and expose full identity in the Inspector.
- Every action reports accepted/running/succeeded/failed distinctly.
- Add and Match are separate explicit operations; discovery observations never silently become configured devices.

## 3. BACnet network configuration

### 3.1 BACnet/IP — Network Property Sheet

| Field | Meaning / validation | UI behavior |
|---|---|---|
| Network name / ID | Canonical AVIC identity; unique in Station scope | Read identity; rename only via typed command |
| Local Device Object ID | Station's BACnet Device instance; must be valid and unique on the BACnet internetwork | Integer editor; reject invalid/reserved or duplicate ID; explain uniqueness scope |
| BACnet network number | Logical BACnet network for this IP segment; unique within internetwork | Integer editor; do not confuse with UDP port or Device ID |
| Adapter / interface | Service-approved local NIC used by BACnet/IP | Enum from Rust host inventory; never accept arbitrary interface text |
| UDP port | BACnet/IP transport port; commonly 47808 / 0xBAC0, but configurable | Integer/hex-aware display; validate 1..65535; show effective port |
| IP device type | Standard, BBMD, Foreign Device only if implemented | Enum; contextual help; hide unsupported modes |
| BBMD address / BDT | Remote BBMD endpoint and broadcast distribution configuration | Structured list; validate IP + UDP port; edit only if implementation supports it |
| Foreign Device registration lifetime | Registration TTL in seconds; must be positive and within driver-supported range | Integer/duration input; show registration state and expiry |
| Enabled | Port/network activation | Typed action, not an optimistic local checkbox; show runtime state separately |
| Status / Fault Cause / Health | Driver-reported communication status | Read-only with timestamp and source |

Validation rules:
- One must not configure multiple BBMDs on the same subnet without a deliberate network design.
- Standard mode is appropriate when an existing BBMD serves the subnet; Foreign Device registers with a remote BBMD to receive forwarded broadcasts; BBMD distributes broadcasts between subnets.
- BBMD/Foreign Device fields are conditional capabilities, not universal visible inputs.

### 3.2 BACnet/MS/TP — Network Port Property Sheet

| Field | Meaning / validation | UI behavior |
|---|---|---|
| Serial interface | OS port selected from Supervisor-approved inventory | Enum; lease state visible; UI never opens port |
| Baud rate | Must match every node on the trunk | Supported enum; mismatch warning |
| Local MS/TP MAC | Station MAC, 0..127, unique on segment | Integer range validation + duplicate check if inventory permits |
| Network number | BACnet logical network for this trunk | Integer; must not collide with another BACnet network |
| Max Master | Highest master MAC address expected on trunk | Range validation 0..127; explain scan/performance effect |
| Max Info Frames | Token-holding frame budget | Positive bounded integer; driver-specific supported range |
| Enabled | Port activation through Supervisor lifecycle | Explicit typed command; display lease and worker state |
| Token/port lease | Exclusive serial ownership | Read-only Supervisor-owned state |
| Baud/parity/data/stop bits | Serial framing where exposed by platform/driver | Enum values; match physical trunk |

MS/TP requirements:
- BACnet MS/TP is a distinct transport path from BACnet/IP.
- Serial ownership is held by Rust Supervisor; worker receives the leased handle and cannot independently open a competing port.
- Show token/lease/generation state, not just a green “connected” badge.

## 4. BACnet Device Manager

### Discovered / Inbox table

Each row is immutable observation evidence. Required columns:
- Protocol;
- Network number;
- Device instance;
- BACnet MAC/address (IP:UDP or MS/TP MAC);
- Vendor ID/name and model only when actually returned;
- Firmware/application version only when returned;
- First seen / last seen;
- source DriverInstance;
- observation ID;
- confidence and evidence basis;
- source timestamp and receive timestamp.

Actions:
- **Discover:** choose eligible network/port and Device ID range where supported; send through Host Owner; display progress and request correlation.
- **Cancel:** stop an active discovery operation if cancellation is supported.
- **Refresh:** reload durable Inbox, not a second live protocol reader.
- **Add:** create a configured Device from a selected observation using a typed, authorized, revision-checked command.
- **Match:** bind an observation to an existing configured Device using a separate typed command.
- **Who Has:** only expose if the driver supports a typed Who-Has operation and required object/name inputs.
- **TSynch:** only expose if time synchronization is implemented, authorized and explicitly confirmed; never auto-sync.
- **DeviceID:** only expose as a real typed identity operation with collision checks.

### Configured Database table

Required columns:
- Device name and canonical Device ID;
- protocol / Network;
- Device instance or Unit ID;
- protocol address;
- vendor/model/firmware (verified only);
- state and Health;
- configured point count;
- last successful transaction;
- configuration revision;
- last error.

Open Device Property Sheet from row selection/double-click/context menu. The Inspector must show configured identity separately from last observed identity.

## 5. BACnet Device and Point discovery

After a device is commissioned, a separate device-level discovery operation enumerates supported BACnet objects/properties. Do not confuse network Who-Is/I-Am discovery with object enumeration.

Point/object view fields, when returned:
- Object Identifier (type + instance);
- Object Name;
- Object Type;
- Present_Value;
- Units;
- Status_Flags;
- Reliability;
- Out_Of_Service;
- writable/property capability evidence;
- read source, timestamp and Quality.

Write rules:
- Do not infer writability from object type alone.
- BACnet command writes must preserve priority-array and relinquish semantics.
- Show command priority, relinquish/default behavior and independent readback only when the implementation supports them.
- Out_Of_Service is a device property with safety implications; do not expose as an ordinary value toggle without explicit authorization and confirmation.

## 6. Modbus TCP Network and Device configuration

### Network-level fields

| Field | Meaning / validation | UI behavior |
|---|---|---|
| Host / IP / endpoint | Target gateway/device endpoint | Validated address or approved endpoint reference |
| TCP port | Commonly 502; configurable for gateways | Integer 1..65535; show effective endpoint |
| Unit ID policy | Unit/Slave identifier used by target/gateway | Explicit per-device or network default; never silently assume |
| Connect timeout | TCP connect deadline | Duration with supported bounds |
| Response timeout | Wait for Modbus response | Duration with supported bounds |
| Retry count / backoff | Retry behavior | Bounded integer + duration; display effective policy |
| Poll scheduler/group | Poll cadence and grouping | Select supported scheduler; show interval and load |
| Enabled / status | Network lifecycle and current communication | Typed command + Runtime status |

### Device-level fields

- Device name / canonical ID;
- host and TCP port (or inherited network endpoint);
- Unit ID (commonly 1..247 for serial device addresses; gateway semantics may vary);
- response timeout override only when supported;
- poll group / scan policy;
- device health, last transaction, last exception and counters.

Do not conflate Modbus Unit ID, register address and AVIC canonical Point ID.

## 7. Modbus RTU serial configuration

| Field | Meaning / validation | UI behavior |
|---|---|---|
| Serial interface | Supervisor-approved port | Enum; exclusive lease status |
| Baud rate | Must match bus devices | Supported enum |
| Data bits | Framing setting | Supported enum |
| Parity | None/Even/Odd as driver supports | Enum |
| Stop bits | Framing setting | Supported enum |
| Unit ID | Target slave address | Per-device; validate driver/protocol range |
| Response timeout | Device response deadline | Duration |
| Inter-message delay / turnaround | Bus timing | Duration; bounded by driver |
| Retry count / max failures | Retry and offline transition policy | Bounded integer |
| Byte order / word order | Register interpretation | Explicit enum per data type; no undocumented implicit default |
| Data mode | RTU or ASCII only if driver supports both | Enum/capability-gated |

Serial settings are cross-field validated. The browser does not open COM/TTY; Supervisor leases the serial resource to one worker. On release/restart, OS ownership must be verifiably relinquished.

## 8. Modbus Point Manager — register mapping

Each configured point must expose:
- canonical Point ID and name;
- Device and Unit ID;
- register family: Coil, Discrete Input, Input Register, Holding Register;
- function code;
- raw protocol address;
- explicit zero-based vs one-based display convention;
- data type (bit, signed/unsigned integer, float, etc.) supported by implementation;
- register width/count;
- byte order and word order;
- scale, offset and engineering unit;
- direction (read-only, write-only, read/write);
- poll group/scan interval;
- Runtime value, raw value if available, Quality, last exception;
- source timestamp, receive timestamp and Generation.

Validation:
- register address and width must fit supported protocol range;
- function code must match register family and read/write direction;
- data type width must match register count;
- byte/word order must be explicit for multi-register values;
- scale/offset must be finite and unit-compatible;
- write operation must validate range and direction.
- Address display must never silently shift the actual wire address.

Write sequence:
1. validate principal, scope, point capability and expected configuration revision;
2. create typed command in Rust Command Gateway;
3. Supervisor fences command by worker generation/epoch and routes it to the correct C worker;
4. worker performs protocol transaction and returns transport/protocol result;
5. AVIC separately reads back the device value;
6. UI shows accepted, transmitted, protocol-acknowledged and readback-verified as distinct states, with Quality and timestamps.

## 9. Driver diagnostics and common cell semantics

Every diagnostics cell includes:
- value;
- source (configured model, Supervisor, Worker telemetry, device response);
- observation timestamp;
- stale threshold / freshness state;
- Generation/Epoch where relevant.

Minimum diagnostics:
- admission/digest identity;
- worker lifecycle and lease;
- endpoint / interface;
- request/success/timeout/retry/protocol-exception counters;
- last successful transaction;
- last error and correlation ID;
- bounded recent event list.

Do not fabricate metrics when telemetry is absent. Display “Not reported” with source explanation.

## 10. Required manager menu matrix

| Selected object | Menu actions | Must not show as active without implementation |
|---|---|---|
| Network | Open, Properties, Refresh, Diagnostics, Enable/Disable if typed | arbitrary socket test, direct port open |
| Driver | Open, Properties, Refresh, Device Manager, Point Manager, Diagnostics, Start/Stop/Restart if typed | worker launch from browser |
| Discovered observation | Inspect, Add, Match, Copy identity | automatic promotion |
| Configured Device | Open, Properties, Discover Objects, Point Manager, Diagnostics | untyped delete/readdress |
| Point | Properties, Watch/Unwatch, Copy IDs, Refresh, Write if typed | optimistic write or fake success |
| Serial port | Inspect inventory, lease diagnostics | browser serial open / bypass lease |

## 11. Sources and version discipline

1. Tridium Niagara Forum 2025 Developer Introduction and Product News — current Niagara 5-era Manager API and BACnet Device Manager UI illustration (toolbar, Database columns, Discover/Cancel/Add/Match/Who Has/TSynch/DeviceID): https://www.tridium.com/content/dam/tridium/en/documents/niagara-forum-2025/developer/tri-NF25_Developer_Introduction_and_Product_News.pdf
2. Tridium IOM Modules Communications Guide, Release 7 — Modbus Async serial and Modbus TCP Gateway context; property sheet examples for response timeout, retry, byte order, inter-message delay, serial framing: https://www.tridium.com/content/dam/tridium/en/documents/document-lists/IOM_Module_Communications_Guide_7.pdf
3. Niagara Modbus Driver Guide — serial and Ethernet property configuration, Modbus RTU/ASCII mode, TCP IP address/port and global network settings. This available guide is for Niagara 4-era modules; use for semantic cross-check, not assumed Niagara 5 defaults: https://downloads.onesight.solutions/Tridium/Niagara%204%20Documents/docModbus.pdf
4. Tridium NiagaraAX BACnet Guide — BACnet/IP adapter, UDP port, network number, Standard/Foreign Device/BBMD, registration lifetime, and MS/TP configuration. Legacy guide; verify exact property names/defaults against current Niagara 5 driver version: https://www.cochranesupply.com/media/assets/product/documents/Tridium/docBacnet.pdf
5. iC Knowledge Base, Niagara BACnet basic configuration — module prerequisites, Local Device Object ID, IP Port, adapter, UDP port and enabling: https://icdocs.ismacontrolli.com/kb/article/bacnet-basic-configuration-steps
6. iC Knowledge Base, Niagara BACnet adding devices — Device Manager discovery, selected network, Device ID, network number and MAC address formats for IP/MS/TP: https://icdocs.ismacontrolli.com/kb/article/bacnet-adding-devices
7. Tridium Niagara Features Timeline — Niagara 5 platform and Workbench UX direction: https://www.tridium.com/us/en/Learn/about-us/niagara-timeline

## 12. Implementation and acceptance rule

This reference is a requirements source, not evidence of completion. For each field and menu item create a traceability row:
- Niagara reference property/action;
- AVIC canonical model field;
- API response or typed command;
- UI component and validation;
- permission/audit rule;
- automated test;
- simulator or real-device evidence;
- readiness status based on merged code/tests at exact SHA.

A manager is not “done” while any visible field lacks a source, validation, action contract, error state or test. No readiness increase from documentation alone.
