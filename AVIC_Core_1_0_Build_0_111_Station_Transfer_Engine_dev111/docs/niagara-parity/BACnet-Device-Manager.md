# Niagara BACnet Device Manager — extracted behavior contract

Source archive: `niagara.zip` (Tridium Niagara 4.7).
Inspected archives: `bacnet-wb.jar`, `bacnet-ux.jar`, `bacnet-rt.jar`, `bacnetUtil-rt.jar`.
This is a semantic porting reference. It records behavior from the shipped HTML5 UX JavaScript, Workbench class signatures, and BACnet runtime bytecode. Do not copy Niagara Java into AVIC.

## 1. Device Manager structure and lifecycle

HTML5 entry point:
- `bacnet-ux.jar!/rc/wb/mgr/BacnetDeviceUxManager.js`
- Extends the generic Driver `DeviceMgr`, with BACnet folder type and subscription depth 1.
- Mixes in the common manager Learn support.
- Uses a BACnet-specific manager template so the job bar is outside the discovery pane and can also display non-discovery jobs.
- Listens for `BacnetDiscoverDevicesJob` completion and refreshes the Learn/discovery table.
- Subscribes to the BACnet network/folder and separately subscribes to each device plus its Device Object. It deliberately avoids subscribing to all descendants at the same relative depth.
- When a new BACnet device is added to the component source, it loads/subscribes that device and its Device Object.
- Ignores frequent `localTime` changes when refreshing the table.
- On destroy, detaches selection and device-added handlers.

The Workbench manager has the same conceptual structure:
- `bacnet-wb.jar`: `com.tridium.bacnet.ui.device.BBacnetDeviceManager`
- `BacnetDeviceModel`, `BacnetDeviceLearn`, `BacnetDeviceController`.

## 2. Device Manager table columns

Source: `bacnet-ux.jar!/rc/wb/mgr/model/BacnetDeviceMgrModel.js`.

The model defines the following columns (icon is separate):
1. Name — editable.
2. Device extensions.
3. Device ID.
4. Status — read-only.
5. Network number — editable.
6. MAC address — editable.
7. Maximum APDU length — hidden by default.
8. Segmentation supported — hidden by default.
9. Vendor name — read-only.
10. Model name — read-only.
11. Firmware revision — read-only.
12. Application software version — read-only.
13. Character set — hidden by default.
14. Enabled — editable, hidden by default.
15. Health — hidden by default.
16. Use COV — editable, hidden by default.
17. Maximum COV subscriptions — editable, hidden by default.
18. Current COV subscriptions — hidden by default.

This distinction matters: Niagara's Device Manager has operational configuration fields in addition to the basic device identity columns. Hidden columns are still part of the manager model and should not be discarded from AVIC's engineering model.

## 3. Device discovery Learn table

Source: `bacnet-ux.jar!/rc/wb/mgr/model/BacnetDeviceLearnModel.js`.

The discovery Learn table defines:
1. Device icon.
2. Device name.
3. Device object identifier.
4. Network number.
5. Link-layer address (rendered according to address type).
6. Vendor name.
7. Model name.
8. Maximum APDU length (hidden).
9. Segmentation support (hidden).
10. Vendor ID (hidden).
11. Object-list size.
12. Character-set encoding (hidden).
13. Firmware revision (hidden).
14. Application software version (hidden).
15. Duplicate flag (hidden).

The table is built from `DiscoveryDevice` structs returned by the discovery job. Device discovery rows are leaves; they do not have children.

## 4. Discovery configuration and network selection

Sources:
- `BacnetDeviceUxManager.js`: `makeDiscoveryNetworks()`, `showDiscoveryConfigDialog()`, `doDiscover()`.
- `bacnet-rt.jar`: `BDeviceDiscoveryConfig`, `BDiscoveryNetworks`, `BBacnetDiscoverDevicesJob`.

The HTML5 manager:
1. Resolves the BACnet network's router table at `bacnetComm/network/routerTable`.
2. Reads the router-table entries and their DNET values.
3. Builds a `DiscoveryNetworks` selection model.
4. Shows a property-sheet dialog for `DeviceDiscoveryConfig`.
5. Submits the configuration as a device-manager job and attaches the returned job to the manager's job bar.

The configuration supports:
- all networks or selected routed networks;
- optional inclusive low/high device-instance range;
- response wait time.

The runtime sends Who-Is:
- unbounded Who-Is when the default/all-device range is selected;
- ranged Who-Is when low/high device instance limits are selected;
- for the local network and each selected remote DNET when the network selection is not “all networks”.

The job then waits for I-Am responses for the configured response interval, processes collected responses, and stops if the job is cancelled. It does not treat the first response as completion.

## 5. I-Am collection, duplicate detection, and link-layer identity

Source: `bacnet-rt.jar`, `com.tridium.bacnet.job.BBacnetDiscoverDevicesJob`.

Observed behavior:
- I-Am responses are filtered by the configured device-instance range and selected network range.
- The received address is annotated with the actual link-layer type of the corresponding network port: BACnet/IP, Ethernet, or MS/TP.
- Responses are accumulated under synchronization while the discovery job is waiting.
- Duplicate detection is based on device object instance number. A second I-Am for the same device instance is retained as a duplicate discovery row rather than silently discarded.
- The HTML5 Learn completion handler reads all `DiscoveryDevice` properties from the completed job, leases the job briefly when mounted, and reloads the discovery table.
- A duplicate row is marked with fault styling in the HTML5 table.

For AVIC, duplicate identity must remain explicit and diagnosable. Do not silently overwrite an existing device or collapse duplicate responses into one record.

## 6. Device metadata acquired after I-Am

Source: `BBacnetDiscoverDevicesJob.discoverDevice()` bytecode and `BDiscoveryDevice`.

The initial I-Am supplies device object identifier, maximum APDU, segmentation support, vendor ID, and source address. Niagara then reads Device Object properties to enrich the discovery row:

| BACnet property | ID | Purpose |
|---|---:|---|
| Object_Name | 77 | Display name; also used to obtain character-set encoding |
| Object_List | 76, array index 0 | Object-list count/size |
| Protocol_Services_Supported | 97 | Service capability bit string; used to infer COV support |
| Vendor_Name | 121 | Vendor label |
| Model_Name | 70 | Model |
| Firmware_Revision | 44 | Firmware |
| Application_Software_Version | 12 | Application version |

Important details:
- Missing metadata remains “unknown”; it is not fabricated from the I-Am packet.
- The name is validated before use as a component name. An invalid name is replaced by an empty name so the normal add flow can choose a safe name.
- Object-list size is obtained by reading array index 0, not by reading the whole Object_List array.
- The discovery result preserves the full address, network number, link-layer type, services-supported bits, and duplicate state.

## 7. Adding a discovered device to the station

Source: `BacnetDeviceUxManager.js`.

- The only discovery-created component type is `BacnetDevice`.
- Proposed component name comes from the discovered device name.
- Proposed values include device object ID, MAC/link-layer address, network number, max APDU, segmentation, vendor/model/firmware/application version, character set, and COV capability.
- COV support is inferred from bit index 5 of the I-Am `servicesSupported` bit string.
- Existing-device matching compares the discovered device object identifier with the configured Device Object identifier in the station.
- The manager's generic Add flow handles the actual creation; discovery itself does not directly mutate the station tree.

AVIC equivalent: discovery observation and engineering acceptance must remain separate steps. Discovery should not silently commit a device into the canonical Station.

## 8. Device Manager commands

Sources:
- `BacnetDeviceUxManager.js`
- `ChangeIdCommand.js`
- `TimeSynchCommand.js`
- `WhoHasCommand.js`
- Workbench: `BacnetDeviceController`.

The manager adds three BACnet commands to the generic Driver Device Manager commands:

### Change Device ID
- Enabled only when exactly one BACnet device is selected in the HTML5 manager.
- Uses a batch editor for device name and Device Object identifier.
- The editor does not directly commit modified IDs into local components.
- It builds a `ChangeDeviceIdConfig` and submits a network job.
- The runtime job is a distinct `BChangeDeviceIdJob`; the change is a network operation, not a local property edit.

### Time Synchronization
- Requires explicit user confirmation.
- Presents time mode (local or UTC) and address scope (local or global).
- Submits a `TimeSynchJob`.
- Completion is reported from the job state and failure cause.
- The protocol uses BACnet TimeSynchronization or UTCTimeSynchronization service; it is not an implicit side effect of discovery.

### Who-Has
- Reuses the selected/all routed network configuration.
- Prompts for `WhoHasConfig`, submits a network job, and displays the returned I-Have responses.
- It is a separate search operation and not a replacement for device discovery.

## 9. AVIC implementation mapping

The Niagara evidence implies these AVIC contracts:

1. **Discovery configuration:** explicit all/selected DNETs, inclusive device instance range, response interval, cancellation.
2. **Discovery lifecycle:** collect I-Am responses for the full response window; preserve per-response source address and link type.
3. **Duplicate handling:** preserve duplicate device-instance observations and surface them as conflicts; never silently overwrite an existing Station device.
4. **Metadata enrichment:** read Device Object metadata as independent, fault-tolerant reads. Preserve unknown/missing values and per-property errors.
5. **Object-list count:** use Object_List array index 0; do not download the full object list merely to display its count.
6. **Learn UI:** preserve the Device Manager table and Learn table separately, including hidden-but-real columns.
7. **Add semantics:** discovery produces candidates; a separately authorized engineering acceptance creates the Station device.
8. **Commands:** Change Device ID, Time Synchronization, and Who-Has are explicit jobs with user confirmation where appropriate, correlated completion, cancellation, and failure cause.
9. **Subscriptions:** avoid broad recursive subscriptions; subscribe to device records and their Device Object data needed by the table.
10. **Architecture:** BACnet protocol exchanges stay in the C Worker; Rust owns discovery orchestration, manager models, canonical Station acceptance, authorization, audit, and command lifecycle.

## 10. AVIC status and non-claims

At the inspected AVIC base branch, the Host Control contract already has BACnet discovery, selected-point reads, point Learn, point facets, priority-array checks, and related BACnet operations. This document does not establish that every Niagara Device Manager behavior is implemented in AVIC.

No claim is made here that Change Device ID, Time Synchronization, Who-Has, full Device Manager columns, or full discovery metadata parity are complete. Each requires a traced AVIC command/worker path and tests before being marked implemented.

## Source inventory inspected

- `bacnet-ux.jar!/rc/wb/mgr/BacnetDeviceUxManager.js`
- `bacnet-ux.jar!/rc/wb/mgr/model/BacnetDeviceMgrModel.js`
- `bacnet-ux.jar!/rc/wb/mgr/model/BacnetDeviceLearnModel.js`
- `bacnet-ux.jar!/rc/wb/mgr/commands/ChangeIdCommand.js`
- `bacnet-ux.jar!/rc/wb/mgr/commands/TimeSynchCommand.js`
- `bacnet-ux.jar!/rc/wb/mgr/commands/WhoHasCommand.js`
- `bacnet-wb.jar: com.tridium.bacnet.ui.device.BBacnetDeviceManager`
- `bacnet-wb.jar: com.tridium.bacnet.ui.device.BacnetDeviceLearn`
- `bacnet-wb.jar: com.tridium.bacnet.ui.device.BacnetDeviceController`
- `bacnet-rt.jar: com.tridium.bacnet.job.BBacnetDiscoverDevicesJob`
- `bacnet-rt.jar: com.tridium.bacnet.job.BDiscoveryDevice`
- `bacnet-rt.jar: com.tridium.bacnet.job.BChangeDeviceIdJob`
- `bacnet-rt.jar: com.tridium.bacnet.job.BTimeSynchJob`
- `bacnet-rt.jar: com.tridium.bacnet.job.BWhoHasJob`
- `bacnet-rt.jar: com.tridium.bacnet.datatypes.BDeviceDiscoveryConfig`


## 11. Runtime command details confirmed from job bytecode

### Change Device ID — remote write plus collision guard

Source: `bacnet-rt.jar: com.tridium.bacnet.job.BChangeDeviceIdJob`.

The job does not simply change the local Device Object identifier:
1. It registers an I-Am listener.
2. It validates that the current-ID and new-ID lists have equal lengths.
3. It resolves every current device in the local BACnet network by its existing Device Object identifier; a missing current device aborts the operation.
4. It rejects duplicate new instance numbers within the submitted batch.
5. For every proposed new instance, it checks the local station database for an existing device with that identifier.
6. It broadcasts a ranged Who-Is for each proposed new instance and listens for I-Am responses for a five-second collision-check window.
7. Only when no collision was detected does it write the remote Device Object's `Object_Identifier` property (property ID 75), with no array index and no explicit priority.
8. After the remote write returns successfully, it updates the local configured Device Object identifier.
9. It unregisters the I-Am listener on completion/failure.

The implementation therefore has a two-sided consistency boundary: collision checks first, remote write second, local engineering model update last. AVIC must not update the local identity before the remote device confirms the change. The job's multi-device behavior also requires batch-wide validation before applying writes.

### Time Synchronization — explicit recipient scope

Source: `bacnet-rt.jar: com.tridium.bacnet.job.BTimeSynchJob`.

- The job must be submitted through `BacnetNetwork.submitDeviceManagerJob()`; it rejects a missing network context.
- The selected time mode chooses BACnet `TimeSynchronization` or `UTCTimeSynchronization`.
- Global scope sends to the global broadcast recipient.
- Local scope enumerates network ports and sends only on ports whose status is OK, constructing a local broadcast recipient from each port's network number.
- Exceptions are recorded as `failureCause` and fail the job.

This is a user-authorized operation with an explicit target scope, not an automatic BACnet clock correction. AVIC's safety policy should require explicit permission before sending it.

### Who-Has — object identifier or name, optional device range

Source: `bacnet-rt.jar: com.tridium.bacnet.job.BWhoHasJob` and `BWhoHasConfig`.

- The job registers an I-Have listener before sending requests.
- It supports search by object identifier or object name.
- It supports either the default device range or an inclusive low/high device-instance range.
- It sends the query to each selected network recipient, then collects I-Have responses for the configured response interval.
- Each I-Have response is retained as a result row; it is not collapsed into a local Station object.
- The listener is unregistered after collection.

For AVIC this should be a separate read-only diagnostic job with a bounded response window and explicit result provenance (network, source address, device/object identity).

## 12. AVIC Device Manager typed job contracts — 2026-12-23

The canonical Rust manager contract now models the three Niagara jobs as distinct operations:
- ChangeDeviceIds
- TimeSynchronize
- WhoHas

Typed request contracts and validation were added:
- Change Device ID validates the whole batch before any network work: non-empty, equal current/new list lengths, BACnet device-instance bounds, and unique target IDs.
- Who-Has requires exactly one selector (Object Identifier or Object Name), validates an optional inclusive device-instance range, rejects control/blank/oversized names, and bounds the response collection window.
- Time Synchronization requires an explicit mode (Local or Utc) and explicit recipient scope (LocalNetworkPorts or GlobalBroadcast). There is no implicit global broadcast default.

**Historical note (2026-12-23):** at this point these operations were contract-only. The implementation has since advanced; see Sections 14–15 below for the traced live command paths and remaining acceptance gates.
## 13. Who-Has / I-Have execution path — 2026-12-23

Niagara Device Manager Who-Has is now wired through one BACnet/IP path:
- HTML5 Device Manager exposes Object Name or Object Identifier search, optional paired Device Instance range and a bounded response window.
- Engineering API validates the typed request and requires the authenticated `DRIVER_CONFIGURE_SCOPE` plus project/Station and installation access.
- Host Control accepts only the strict `who_has_bacnet_objects` v2 operation, validates selector/range/window and dispatches to the active BACnet Worker through the existing Supervisor channel.
- C Worker sends BACnet Who-Has using the pinned stack's `Send_WhoHas_Name` / `Send_WhoHas_Object`, registers an I-Have handler, collects only responses matching the active selector and requested Device Instance range, deduplicates by Device/Object/source/name, and returns bounded results with source MAC/address.
- Collection is bounded to 128 distinct responses. Overflow is explicit as `truncated=true`; response window is 100..30000 ms and uses a monotonic deadline. Unsolicited I-Have traffic outside an active query is ignored.
- Simulator E2E now exercises both Object Identifier and Object Name queries and verifies returned Device ID, Object ID, Object Name and BACnet/IP source address.

**Remaining verification gate:** the C Worker and Rust Supervisor CI jobs must pass on the exact current HEAD, then the simulator E2E must run successfully. No physical BACnet device acceptance is implied by simulator coverage. At that historical checkpoint Time Synchronization and Change Device ID were contract-only; see Section 14 for the later implementation trace.
Who-Has HTTP acceptance extension:
- The existing ignored Linux real-worker HTTP E2E now exercises the Device Manager `device-manager/who-has` route after Point Learn, using the same supervised real C Worker and pinned BACnet simulator.
- The test asserts the API response includes the correlated Device Instance, Object Identifier and source endpoint. It is an executable test gate; it remains unverified until the ignored E2E job is actually run in CI.

## 14. Device Manager command implementation — 2026-12-24

The current PR #285 line exposes the three Niagara Device Manager operations through the existing Station/Host/Supervisor/C Worker path:

- **Who-Has:** read-only Object Identifier or Object Name query, bounded response window, I-Have correlation and source provenance. Simulator and ignored HTTP E2E coverage exist; acceptance remains gated on the exact-head CI/E2E result.
- **Time Synchronization:** HTML5 Device Manager form requires explicit Local/UTC mode and Local Network Ports/Global Broadcast scope. Global Broadcast requires a second UI confirmation. Rust API checks the dedicated `bacnet.time_sync` authorization scope; Host/Supervisor dispatches to the BACnet/IP C Worker. The C Worker encodes TimeSynchronization or UTCTimeSynchronization and sends to the selected BACnet broadcast recipient. Current C Worker sends Local scope on its configured local BACnet/IP datalink; it does not yet enumerate multiple Niagara network ports. It is a one-way BACnet service: successful datalink send is not proof that remote device clocks were updated. No remote acknowledgement is claimed.
- **Change Device ID:** HTML5 Device Manager accepts equal-length current/new Device Instance batches and confirms the remote operation. Rust performs batch validation, local Station collision checks, authorization and active Supervisor dispatch. C Worker resolves each source from the discovered network, rejects ambiguous/missing sources and target IDs already discovered, then performs a five-second ranged Who-Is collision probe for every target before sending any write. It writes Device Object `Object_Identifier`, waits for the BACnet WriteProperty result, reads the property back, and only then includes the mapping in its confirmed result.
- **Station commit boundary:** Rust verifies the complete set of old/new mappings, all WriteProperty ACKs and the explicit `all_readbacks_verified` result before updating Device protocol addresses, ProxyExt device identities, schedules, calendars, notification classes, event enrollments and trend-log references. The update is persisted under the Station generation CAS. Partial remote success is returned as reconciliation-required and does not partially mutate the canonical Station model. A lost Station CAS triggers a reverse Worker operation for the confirmed prefix; rollback success is separately checked.
- **UI truthfulness:** the Tree reports success only when both ACK and readback verification are true and the Station transaction is committed. On partial remote failure it reports that the Station model was not changed and requires Discovery/reconciliation; it does not claim a partial Station save.

## 15. Remaining acceptance gates (not claimed complete)

1. Add simulator E2E coverage for Time Synchronization packet mode/scope, including a local-network broadcast and global broadcast recipient assertion.
2. Add Change Device ID simulator E2E for a full successful batch, collision rejection before any write, WriteProperty error/timeout, readback mismatch, and partial remote failure with Station unchanged.
3. Exercise Station CAS loss and reverse-operation recovery under a concurrent engineering edit.
4. Verify authorization/audit behavior for both commands on the real HTTP route, including denied users and global broadcast confirmation.
5. Run BACnet C Worker, Rust Supervisor, HTML5 Tree, Architecture Gate and Rust-only Release Guard on the exact final PR head. Simulator coverage is not physical-device acceptance.
