# BACnet History, Schedule, Configuration and Alarm — Niagara ZIP extraction

Behavioral extraction from the supplied Niagara ZIP runtime classes. This is a semantic specification for native AVIC implementation; no Niagara Java classes are copied into AVIC.

Inspected classes:
- Discovery: BBacnetDiscoverTrendLogsJob, BBacnetDiscoverSchedulesJob, BBacnetDiscoverConfigJob, BBacnetDiscoverJob, BDiscoveryLog, BDiscoverySchedule, BDiscoveryConfig.
- History: BacnetTrendLogUtil, BBacnetTrendLogRemoteExt, BBacnetHistoryDeviceExt, BBacnetTrendRecord and typed Numeric/Boolean/Enum/String/BitString trend log extensions.
- Schedule: BBacnetScheduleDeviceExt, BBacnetScheduleImportExt, BBacnetScheduleExport, ScheduleSupport0, ScheduleSupport4, ScheduleType.
- Alarm/event: BBacnetEventProcessor, BBacnetAlarmDeviceExt, BEventHandler, BHashedEventBuffer, AckAlarmRequest, AsyncEventNotificationRequest, BBacnetEventSource.

## 1. Trend Log discovery

Niagara's discovery job accepts BACnet object types 20 (Trend Log) and 27 (Trend Log Multiple). It reads Log_DeviceObjectProperty (132) and Description (28), then proposes a history component with object name, object identifier, inferred record type and description.

History type resolution is ordered:
1. If Log_DeviceObjectProperty is successfully read, inspect its referenced object/property and use BACnet property metadata to determine the corresponding Niagara history record type.
2. If metadata resolution is not sufficient, inspect existing Trend Log records and infer the record type from actual record encoding/type specification.
3. If still unresolved, use the referenced ASN type as a fallback.
4. If resolution fails, retain an explicit unknown type and add a job-log diagnostic; do not silently invent a numeric history.

Trend Log Multiple is not assumed to be one generic history. Its record stream/type metadata must be inspected. Discovery returns a proposal; it does not immediately create or start a local history.

## 2. Remote Trend Log runtime

BBacnetTrendLogRemoteExt models a remote BACnet Trend Log/Trend Log Multiple and exposes remote objectId, propertyId and arrayIndex; activePeriod, interval, changeTolerance; totalRecordCount, precision, minRolloverValue, maxRolloverValue; COV resubscription interval; and startLogging, stopLogging and subscribeOnCoVSubscriptionInterval actions.

Start/stop are lifecycle transitions, not cosmetic UI flags. The extension keeps device/transport references, subscription state, a timer ticket and the last value used for change detection. It validates the logging interval before scheduling. An interval callback acquires remote data and appends a local history record. A successful COV subscription can replace ordinary polling for supported sources and is renewed on its configured interval. Subscription setup is guarded by device discovery/liveness (Who-Is/I-Am) and transport state. When COV cannot be maintained, the extension uses its non-COV acquisition path rather than treating the log as healthy without data. Stop cancels scheduled work and remote subscription and prevents later callbacks from appending records.

Remote acquisition, local history storage and local BACnet Trend Log export are three distinct roles.

## 3. Trend Log record and range semantics

BacnetTrendLogUtil provides local history append and remote Trend Log range decoding. Its range API supports read-all, by-position, by-time and by-sequence operations. Range operations preserve BACnet record sequence and record count. Sequence numbers are bounded by BACnet's maximum sequence value and use wrap-aware increment logic; they are not unbounded signed integers.

Record conversion is type-specific: numeric, boolean, enumerated, string and bit-string records have distinct encodings and value conversion. Records can carry status/error information and timestamps. Do not flatten all records to numeric samples or discard status/timestamp fields.

The utility also handles local history append and buffer-full behavior. A local BACnet Trend Log's record buffer, total record count, rollover and out-of-service state are part of BACnet object semantics. AVIC must explicitly map canonical history storage to these fields and persist rollover/sequence state.

## 4. Schedule discovery

Niagara schedule discovery accepts BACnet object type 17 (Schedule) and type 6 (Calendar). Calendar proposals are treated as calendar schedules and primarily need Description (28).

For Schedule objects, the property set depends on remote Protocol Revision:
- revision 4+: Schedule_Default (174), Present_Value (85), List_Of_Object_Property_References (54), Description (28);
- pre-revision 4: Present_Value (85), List_Of_Object_Property_References (54), Description (28).

Schedule type inference order:
1. For revision 4+, decode Schedule_Default (174) and infer type from its BACnet application value.
2. If unavailable/undecodable, infer from Present_Value (85).
3. If unresolved, inspect Weekly_Schedule (123) entries and encoded time/value pairs.
4. Then inspect Exception_Schedule (38), including special-event periods and their time/value lists.
5. If still unresolved, fall back to String schedule type and log diagnostics rather than guessing Boolean/Numeric/Enum.

Discovery proposals include schedule name, object identifier, inferred data type, schedule type and Description. Reading Present_Value alone is not enough to reconstruct the weekly calendar.

### Schedule codec: decoded and encoded structures

ScheduleSupport0 is the common BACnet schedule codec. It explicitly decodes/encodes:
- Calendar entries: single dates, date ranges, date lists and week-and-day patterns;
- daily schedules: ordered time/value pairs;
- weekly schedules: seven daily schedules;
- exception schedules: special-event dates/periods, priority and daily time/value list;
- Schedule_Default values;
- typed values for Boolean, Numeric, Enum and String schedules.

The codec maps BACnet wildcard/special date values to Niagara date-schedule representations and validates special month/day combinations. It distinguishes unspecified time/date fields from real values. Exception schedules are sorted by a schedule comparator for stable encoding. A date/time entry is not just a string; it is a typed BACnet date/time structure with wildcard semantics.

The daily schedule decoder uses the already-inferred schedule value type to decode each time/value pair. Boolean, numeric, enum and string values have separate encode/decode paths. A type mismatch or invalid ASN value is an error, not a reason to reinterpret the schedule as a different type halfway through.

ScheduleSupport4 is a version-specific implementation layered over ScheduleSupport0. It changes compatibility behavior for the newer schedule representation; do not assume one byte-level encoder is correct for all protocol revisions. AVIC should select codec behavior using the remote device protocol revision and preserve the original schedule type across import/export.

### Schedule import/export contracts

Import maps a remote BACnet Schedule into a local Niagara schedule representation; export maps a local schedule to a BACnet Schedule object. ScheduleSupport0 and ScheduleSupport4 separate compatibility/encoding behavior for older and newer schedule object semantics. Schedule type changes are explicit jobs because changing type may require rebuilding encoded weekly/exception values and corresponding BACnet properties.

AVIC should keep canonical schedule data (weekly periods, exception dates/periods, default value, effective value, time zone and references) separate from BACnet wire representation. A remote discovery row is not a committed local schedule until accepted and validated.

## 5. Configuration-object discovery

BBacnetDiscoverConfigJob accepts all discovered BACnet object identifiers. For each object it proposes object name and identifier, primary value when present, Description (28), and BACnet object TypeInfo specifications as a semicolon-separated type-spec list.

This path is broader than schedule/trend-log discovery and does not filter to one hard-coded object class. AVIC must preserve unknown object types and expose object metadata/type specification rather than discarding objects because the current UI lacks a specialized editor.

## 6. Alarm/event processing

Niagara's BACnet event path has distinct layers: EventNotification reception/parsing; event/alarm state processing and local alarm record creation/update; routing/forwarding through configured event processors; optional BACnet acknowledgement back to the originating device; event buffering/deduplication and alarm-state tracking.

BBacnetEventProcessor stores the process identifier used for BACnet event routing. BBacnetAlarmDeviceExt maintains BACnet alarm-device state/association. BEventHandler processes event notifications. BHashedEventBuffer is a dedicated hashed buffer for event deduplication/correlation; it is not the COV notification queue.

Confirmed and unconfirmed EventNotification are distinct transport paths. Confirmed notifications use the confirmed-service response path; unconfirmed notifications do not receive SimpleACK. Application event processing and protocol acknowledgement must remain separate failure domains.

### Event state, transitions and notification payload

AsyncEventNotificationRequest builds EventNotificationParameters from the Niagara alarm record and source state. The request retains the event object identifier, process ID, recipient, confirmed/unconfirmed preference, from-state, to-state and offnormal-to-state. Notify type and event type are resolved separately. The notification payload is event-type-specific, not one generic property-value blob.

Observed payload families include:
- change-of-state (binary and multistate);
- out-of-range / floating-limit values for analog events;
- reliability and command-failure values;
- character-string change;
- elapsed-active-time;
- buffer-ready for Trend Log events.

For change-of-state notifications, the encoder includes the appropriate new state and status flags. For analog/reliability/command-failure cases, it builds the corresponding BACnet notification parameter structure and typed Present_Value/feedback values. Trend Log Buffer_Ready is a distinct event payload and includes log buffer/record context.

The sender chooses confirmed or unconfirmed EventNotification according to the recipient configuration. The request may also carry an ack-alarm-and-normal policy; this affects how event transitions/ack requirements are handled and must not be collapsed into a generic “send alarm” switch.

### Event correlation and duplicate handling

BHashedEventBuffer correlates alarm records using the BACnet event identity, including initiating device, event object, process identifier and Niagara alarm UUID where available. It supports put/remove/get and record checks under synchronization. A single event object can have multiple process IDs and transitions; object ID alone is not a sufficient deduplication key.

BEventHandler handles the state transitions around Offnormal, Fault and Normal, the alarm/ack state, event priority, source routing and other outstanding unacknowledged/non-normal records. When an event returns to Normal, other outstanding alarm records for the same source may need to be updated/closed according to their state. The implementation uses event transition bits and Niagara source-state mapping; AVIC must preserve the state machine rather than mapping all events to one boolean active flag.

## 7. Alarm acknowledgement

AckAlarmRequest reconstructs BACnet process ID, event object identifier and device object identifier from alarm-record facets. It resolves the device's current BACnet address from the device registry; if the address is absent, it does not send acknowledgement. It derives acknowledgement timestamp from the alarm record and uses the alarm user, with station identity fallback if no user is present.

It checks the alarm's stored BACnet states requiring acknowledgement. If none require BACnet acknowledgement, it completes the local Niagara alarm acknowledgement path without sending an unnecessary remote acknowledgement. Otherwise it constructs AcknowledgeAlarm using event state, event object, process identifier, timestamp, acknowledging source and device character-set context. AVIC cannot implement alarm acknowledgement as just local ack=true: it needs originating device/object/process/state identity and must send BACnet acknowledgement when required.

AVIC acknowledgement must be audited with authenticated operator identity and exact BACnet event identity. Protocol result and local alarm acknowledgement state must be reconciled explicitly; do not mark remote acknowledgement successful merely because a command was queued.

## 8. AVIC implementation contracts

| Subsystem | Niagara behavior to preserve |
|---|---|
| Trend Log discovery | object types 20/27; Log_DeviceObjectProperty metadata; infer actual record type |
| Remote Trend Log | explicit start/stop, interval validation, COV renew or polling fallback |
| History adapter | typed records, timestamps, status, sequence wrap, range-by-position/time/sequence |
| Schedule discovery | Calendar/Schedule filtering; revision-specific properties; infer from default/PV/weekly/exception |
| Schedule codec | wildcard dates, daily time/value pairs, weekly and exception schedules, type-specific values |
| Schedule import/export | separate remote import and local BACnet export, revision-aware codec |
| Configuration discovery | preserve all object types, primary value, description and TypeInfo |
| Alarm receiver | confirmed/unconfirmed event paths, event state and device association |
| Event encoder | event-type-specific payloads and recipient confirmed mode |
| Alarm buffer | correlation by device/event/process/UUID; dedup and transition tracking |
| Alarm acknowledgement | reconstruct remote event identity, send AcknowledgeAlarm when required, reconcile ACK result |

## 9. Security and ownership boundary for AVIC

- Rust owns canonical histories, schedules, alarms, configuration objects, user-facing managers, validation, audit and command authorization.
- BACnet C Worker performs BACnet service encoding/decoding and protocol I/O only.
- All remote commands require Rust authorization/authority/lease/fencing; alarm acknowledgement must not bypass operator identity or audit.
- Discovery is observational. It cannot create or modify Station objects without explicit acceptance and validation.
- No schedule write, history configuration write, alarm ACK or other remote command is enabled merely because Niagara behavior has been documented.
- No Python runtime, scripts, tests or release tooling are introduced.

## 10. Remaining extraction and non-claims

This document does not claim AVIC already implements Niagara-equivalent BACnet Trend Log import, schedule import/export, configuration discovery, event notification processing or remote alarm acknowledgement. The inspected classes establish behavior and data contracts. Remaining source work includes complete ScheduleSupport4/0 edge-case compatibility, every EventNotification transition and alarm-state mapping, Trend Log Multiple record decoding edge cases, and exact error/retry behavior for remote history COV resubscription.
