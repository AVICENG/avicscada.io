# AVIC Niagara 5-style Driver Workbench Contract

**Status:** UI/engineering contract; not a claim that the panels or command paths are implemented.
**Baseline inspected:** `490abc12540ba2c9a26c4fc77a9a358d3213beb5`.
**Parent work:** PR #226; issues #228, #229, #230.

## 1. Product rule

AVIC uses the Niagara 5 Workbench interaction model as a functional reference: one engineering shell, a persistent object tree, manager views, property sheets, contextual actions, status/progress and a bottom dock. This is a behavior and workflow reference, not a pixel-for-pixel copy.

There must be one canonical HTML5/JavaScript Workbench. Do not fork another tree or revive the legacy Python interface. The browser talks only to the authenticated Rust Engineering API. Rust owns model validation, commands, Runtime coordination, authorization and audit. Rust Supervisor owns worker lifecycle. C workers perform protocol I/O only.

A control is either:
- implemented and connected to a typed, authenticated Rust API command; or
- disabled with a visible, specific reason and a link/label identifying the missing capability.

No fake buttons, no inert menus, no browser-to-worker path, no hidden JSON-only workflows.

## 2. Shell layout

- **Top menu:** File, Edit, View, Tools, Window, Help. Context-sensitive protocol commands are shown only for the selected object and its declared capabilities.
- **Toolbar:** project/station breadcrumb, current manager, refresh, command progress, connection and authorization status.
- **Navigator:** resizable tree: Project → Application → Station → Networks → Network → Driver → Device → Points. Discovery Inbox is a sibling evidence collection, never an implicitly configured Device.
- **Workspace:** tabbed central area. Opening an object or manager creates/activates a tab; closing a tab does not mutate configuration.
- **Bottom dock:** Inspector, Watch, Jobs/Progress, Alarm & Event, Journal. Dock is resizable and collapsible.
- **Object row:** icon/type, name, state/quality marker where meaningful, selection, expand/collapse, three-dot menu and right-click menu.
- **Language:** RU/EN parity for labels, validation, errors, empty states and menu actions.
- **Accessibility:** keyboard traversal, Enter/Space activation, Escape dismissal, visible focus, aria labels/roles, no color-only status encoding.

## 3. Shared manager primitives

### 3.1 Manager header
Every manager header shows:
- manager name and selected Project/Application/Station/Network/Driver scope;
- object count and filtered count;
- data freshness / last refresh;
- refresh action;
- context-appropriate Create/Discover/Commission action only when supported;
- search/filter and saved-view affordance only when persistence exists.

### 3.2 Tables
All data tables share:
- explicit column headings and stable canonical row identity;
- sort direction and filter state;
- optional column chooser with persisted per-user preferences only after a preferences API exists;
- selection, multi-selection only for safe batch operations;
- empty, loading, stale, permission-denied and failed states;
- row context menu;
- no truncated critical identity without a way to inspect/copy the full value.

A cell is not decoration. Each cell has a defined source, unit/format, freshness semantics and null/unknown representation. Live values are visually distinct from configured values.

### 3.3 Property Sheet / Inspector
The inspector is grouped into General, Configuration, Protocol, Runtime, Security and History sections as applicable. It distinguishes:
- canonical configured value;
- effective Runtime value;
- read-only observed evidence;
- pending/uncommitted edit;
- stale revision/conflict.

Editing uses explicit Edit → Validate → Apply/Cancel. Apply is unavailable until a typed Rust mutation endpoint, authorization scope, expected revision/CAS and audit path exist.

### 3.4 Inputs
Every input declares:
- semantic field name and help text;
- type (text, integer, decimal, enum, address, duration, boolean, secret);
- units and accepted range/format;
- default and whether default is safe;
- cross-field validation;
- permission needed to view/edit;
- persistence/commit semantics;
- error message and invalid-field focus behavior.

Secret values are write-only or masked; they are never placed in local storage, URL parameters, logs or diagnostic output.

### 3.5 Menus
Menus are generated from object kind + capability + authorization, not from visual guesses. Each action has:
- label and optional shortcut;
- exact target identity;
- typed command/API endpoint;
- required scope;
- confirmation policy;
- progress/result reporting;
- audit record;
- disabled reason if unavailable.

## 4. Network Manager

Network Property Sheet groups:
1. General: name, canonical ID, protocol family, owning Station, revision, enabled state.
2. Transport: selected transport and its protocol-specific fields.
3. Communication: connection state, last success, last error, timeout/retry policy.
4. Security: credentials reference/secret alias, never plaintext.
5. Runtime: worker/lease/generation status where available.

### BACnet/IP fields
- local interface (selected from service-approved interfaces);
- UDP port;
- broadcast/network scope;
- BBMD and Foreign Device Registration fields only when explicitly supported by the implementation;
- device/network identity and discovery scope.

### BACnet MS/TP fields
- serial interface;
- baud rate;
- local MAC;
- Max Master and Max Info Frames;
- token/port lease status;
- exclusive ownership and worker lifecycle status.

### Modbus TCP fields
- host/IP or approved endpoint reference;
- TCP port;
- Unit ID policy;
- connect/read/write timeout;
- retry/backoff;
- poll group defaults.

### Modbus RTU fields
- serial interface;
- baud, parity, data bits, stop bits;
- Unit ID;
- response timeout and inter-frame/turnaround policy;
- exclusive serial lease status.

Validation must reject invalid ranges, unsupported transport combinations and untrusted interface paths. The UI never opens a serial port or network socket itself.

## 5. Driver Manager

Driver Property Sheet:
- manifest ID/version and protocol;
- configured transport and owning Network;
- worker executable identity/digest and admission status;
- enabled/disabled state;
- current worker lifecycle state;
- Generation/Epoch and lease status;
- health, last successful transaction, last error;
- bounded counters (requests, successes, timeouts, retries, protocol exceptions);
- last refresh and source of each status field.

Actions, capability-gated:
- Open / Properties;
- Refresh;
- Discover;
- Diagnostics;
- Start / Stop / Restart only through typed Supervisor commands;
- Enable / Disable only through canonical configuration commands.

The UI must not claim a Worker is running based on a configured driver row alone.

## 6. Device Manager

Two-pane view:
- **Discovered:** immutable observations from the Station Discovery Inbox;
- **Database:** configured Devices from the canonical Station model.

Discovered columns:
- protocol;
- protocol address / instance;
- manufacturer/model only when verified;
- identity evidence;
- confidence and confidence basis;
- first/last observed;
- source DriverInstance;
- observation ID.

Database columns:
- configured Device name;
- canonical Device ID;
- protocol address;
- verified identity;
- state/health;
- point count;
- configuration revision.

Actions:
- Discover, Cancel, Refresh;
- Add Observation as Device (explicit typed command, confirmation, CAS, audit);
- Match Observation to Device (separate typed command, confirmation, CAS, audit);
- open Device Property Sheet.

An observation never becomes a Device automatically. The UI reports progress and only refreshes the Inbox after durable commit. Missing sink, timeout, malformed response, stale generation, authorization failure or persistence conflict must be shown as an error, not success.

## 7. Point Manager

Columns:
- Name;
- canonical Point ID;
- Device;
- protocol object/register;
- value type;
- unit;
- direction;
- access;
- poll/scan policy;
- configured value/override if supported;
- Runtime value;
- Quality;
- status flags;
- source ID;
- source timestamp;
- receive timestamp;
- Generation.

Features:
- filter by name, ID, Device, protocol object/register, type, direction, access and quality;
- sort and group by Device/type;
- select a row to populate Inspector;
- Watch selected point(s) in bottom dock;
- copy canonical ID and protocol address.

Point Property Sheet:
- identity and ownership;
- source binding;
- protocol-specific object/register;
- type, units, scaling and conversion;
- direction and read/write semantics;
- limits and writable range;
- poll/scan policy;
- alarm/history enablement and deadband where supported;
- revision and audit metadata.

Runtime Watch is read-only. A write command must use the Rust Command Gateway → Supervisor → C Worker path, and the UI must show command acceptance separately from device readback. Readback value and Quality are the authoritative confirmation; a successful enqueue is not proof of device write.

## 8. Protocol-specific views

### BACnet
Show supported, verified fields:
- device instance, network number and MAC/address;
- Who-Is/I-Am discovery evidence;
- object identifier/type and object name;
- Present_Value, units, status flags, reliability and Out_Of_Service where exposed;
- COV subscription state or polling status only when implemented.

Do not assume every object/property is writable. Preserve BACnet priority-array and relinquish semantics if command support is added.

### Modbus
Show supported, verified fields:
- Unit/Slave ID;
- function code;
- coil/discrete input/input register/holding register;
- address/reference and zero/one-based display convention;
- data type, word order and byte order;
- scale/offset and engineering unit;
- poll group and last exception/timeout.

Do not conflate protocol address with canonical AVIC Point ID.

## 9. Diagnostics / Communications

The Diagnostics panel contains:
- worker state and admission evidence;
- connection state and current endpoint;
- Generation/Epoch and lease ownership;
- bounded counters and recent error summaries;
- last successful transaction and timestamps;
- bounded diagnostic events with severity, source and correlation ID.

All data comes through existing Rust-owned APIs and the single Host Owner/Runtime ownership model. Do not add a second reader or a browser-to-C-worker diagnostic socket.

## 10. Context menus

### Tree row
- Open;
- Properties;
- Expand/Collapse;
- Refresh;
- object-specific manager shortcut;
- Copy canonical ID;
- Copy full path;
- Create/Remove only when typed mutation commands exist and are authorized.

### Device row
- Open Device;
- Properties;
- Point Manager filtered to Device;
- Diagnostics;
- Refresh;
- Copy protocol address / canonical ID;
- Match/Add only in the Discovered evidence context and only via typed commissioning commands.

### Point row
- Open Property Sheet;
- Watch / Stop Watching;
- Copy Point ID;
- Copy protocol object/register;
- Refresh;
- Write only when a typed command path and permission exist; require value validation and show independent readback.

No context menu item is shown as active if it has no implementation.

## 11. API and safety boundary

- HTML/JS → authenticated Engineering API only.
- Read APIs return explicit source, revision, freshness and authorization errors.
- Mutations are typed Rust commands with principal/scope, project/application/station/network/driver identity, expected revision/CAS and audit context.
- Host Control is the only route for Supervisor/Worker lifecycle and Discovery operations.
- The HTTP/Engineering host does not spawn Supervisor/Workers.
- Rust Supervisor is the only process owner; C Workers remain protocol I/O workers.
- No implicit Discovery promotion, no direct browser-to-worker access, no parallel Runtime/Discovery reader.

## 12. Delivery and evidence gates

1. Consolidate on the existing Workbench entry point and shared primitives.
2. Complete read-only Network, Driver, Device, Point and Diagnostics panels against verified APIs.
3. Complete Runtime Host production composition and durable Discovery sink (#228).
4. Wire Device Manager Discover through Host Control (#229).
5. Add typed Rust mutation/commissioning/command APIs before enabling Add, Match, edit, Start/Stop or Write.
6. Verify BACnet simulator discovery and bidirectional read/write/readback.
7. Verify Modbus TCP simulator discovery and bidirectional read/write/readback.
8. Verify BACnet MS/TP and Modbus RTU with real exclusive serial ownership.
9. Only then attempt real-controller commissioning.

Readiness percentages are based on merged code and tests at an exact SHA, never on this contract, UI mockups or planned endpoints.
