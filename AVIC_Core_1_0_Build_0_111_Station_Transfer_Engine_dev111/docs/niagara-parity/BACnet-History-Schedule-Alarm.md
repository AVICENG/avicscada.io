# BACnet History, Schedule, Configuration and Alarm — Niagara ZIP extraction

Behavioral extraction from the supplied Niagara ZIP runtime classes. This is a semantic specification for native AVIC implementation; no Niagara Java classes are copied into AVIC.

Inspected classes:
- Discovery: BBacnetDiscoverTrendLogsJob, BBacnetDiscoverSchedulesJob, BBacnetDiscoverConfigJob, BBacnetDiscoverJob, BDiscoveryLog, BDiscoverySchedule, BDiscoveryConfig.
- History: BacnetTrendLogUtil, BBacnetTrendLogRemoteExt, BBacnetHistoryDeviceExt, BBacnetTrendRecord and typed Numeric/Boolean/Enum/String/BitString trend log extensions.
- Schedule: BBacnetScheduleDeviceExt, BBacnetScheduleImportExt, BBacnetScheduleExport, ScheduleSupport0, ScheduleSupport4, ScheduleType.
- Alarm/event: BBacnetEventProcessor, BBacnetAlarmDeviceExt, BEventHandler, BHashedEventBuffer, AckAlarmRequest, AsyncEventNotificationRequest, BBacnetEventSource.

## 1. Trend Log discovery

Niagara's discovery job accepts BACnet object types 20 (Trend Log) and 27 (Trend Log Multiple). It reads the Log_DeviceObjectProperty reference (property 132) and Description (property 28), then proposes a history component with object name, object identifier, inferred record type and description.

History type resolution is ordered:
1. If Log_DeviceObjectProperty is successfully read, inspect its referenced object/property and use the BACnet property metadata to determine the corresponding Niagara history record type.
2. If metadata resolution is not sufficient, inspect existing Trend Log records and infer the record type from the actual record encoding/type specification.
3. If still unresolved, use the referenced ASN type as a fallback to guess the history record type.
4. If the resolution path throws or cannot establish a supported type, keep an explicit unknown type and add a job-log diagnostic; do not silently invent a numeric history.

This is important for Trend Log Multiple: the discovery is not simply “object type 27 means one history”. Its record stream/type metadata must be inspected. Discovery returns a proposal; it does not immediately create or start a local history.

## 2. Remote Trend Log runtime

BBacnetTrendLogRemoteExt models a remote BACnet Trend Log/Trend Log Multiple and exposes:
- remote objectId, propertyId and arrayIndex;
- activePeriod, interval, changeTolerance;
- totalRecordCount, precision, minRolloverValue, maxRolloverValue;
- COV resubscription interval;
- startLogging, stopLogging and subscribeOnCoVSubscriptionInterval actions.

The extension supports both periodic polling and COV-triggered acquisition depending on the remote log configuration and its source behavior. Start/stop are lifecycle transitions, not cosmetic UI flags. The runtime keeps device/transport references, subscription state, a timer ticket and the last value used for change detection.

When logging is active:
- interval validity is checked before scheduling;
- a scheduled interval elapse triggers remote property acquisition and local history append;
- a successful COV subscription can replace ordinary polling for the supported remote source; the subscription is renewed on its configured resubscription interval;
- COV subscription setup is guarded by device discovery/liveness (Who-Is/I-Am handling) and transport state;
- when COV cannot be maintained, the extension uses its non-COV acquisition path rather than treating the log as healthy without data;
- stop cancels scheduled work and remote subscription, and prevents later callbacks from appending records.

A remote Trend Log is different from a Niagara local history that is exported as a BACnet Trend Log object. Keep remote acquisition, local history storage and local BACnet export as three distinct roles.

## 3. Trend Log record and range semantics

BacnetTrendLogUtil provides local history append and remote Trend Log range decoding. Its range API supports:
- read all records;
- read by position;
- read by time;
- read by sequence number.

Range operations preserve BACnet record sequence and record count information. Sequence numbers are bounded by BACnet's maximum sequence value and use wrap-aware increment logic; AVIC must not assume sequence numbers increase forever as an unbounded signed integer.

Record conversion is type-specific: numeric, boolean, enumerated, string and bit-string records have distinct record encodings and value conversion. Trend Log records can also carry status/error information and timestamps. Do not flatten all records to a numeric sample or discard status/timestamp fields.

The utility also handles local history append and buffer-full behavior. The local BACnet Trend Log's record buffer, total record count, rollover and out-of-service state are part of the BACnet object semantics. An AVIC adapter must explicitly define how its canonical history store maps to these BACnet fields and how rollover/sequence state is persisted.

## 4. Schedule discovery

Niagara schedule discovery accepts BACnet object type 17 (Schedule) and type 6 (Calendar). Calendar proposals are treated as calendar schedules and primarily need Description (property 28).

For Schedule objects, the property set depends on the remote device Protocol Revision:
- revision 4 and later: Schedule_Default (174), Present_Value (85), List_Of_Object_Property_References (54), Description (28);
- pre-revision 4: Present_Value (85), List_Of_Object_Property_References (54), Description (28).

The schedule data type is inferred in this order:
1. For protocol revision 4+, decode Schedule_Default (174) and infer the schedule type from its BACnet application value.
2. If not available/decodable, infer from Present_Value (85).
3. If still unresolved, inspect Weekly_Schedule (123) entries and their encoded time/value pairs.
4. Then inspect Exception_Schedule (38), including special-event periods and their time/value lists.
5. If no reliable type can be established, Niagara falls back to a String schedule type and records diagnostics rather than guessing a numeric/boolean/enum type.

Discovery proposals include schedule name, object identifier, inferred data type, schedule type and Description. A schedule object can therefore require decoding of both weekly and exception schedule structures; merely reading Present_Value is not enough to reconstruct its weekly calendar.

### Schedule import/export contracts

The schedule runtime has separate import and export roles:
- import maps a remote BACnet Schedule into a local Niagara schedule representation;
- export maps a local schedule to a BACnet Schedule object;
- ScheduleSupport0 and ScheduleSupport4 separate compatibility/encoding behavior for older and newer schedule object semantics;
- schedule type changes are handled as explicit jobs because changing the schedule's data type can require rebuilding the encoded weekly/exception values and the corresponding BACnet object properties.

AVIC should keep canonical schedule data (weekly periods, exception dates/periods, default value, effective value, time zone and references) separate from the BACnet wire representation. A remote schedule discovery row is not a committed local schedule until the user accepts and validation succeeds.

## 5. Configuration-object discovery

BBacnetDiscoverConfigJob accepts all discovered BACnet object identifiers. For each object it proposes:
- object name and object identifier;
- primary value when present;
- Description (property 28);
- BACnet object TypeInfo specifications as a semicolon-separated type-spec list.

The configuration discovery path is intentionally broader than schedule/trend-log discovery. It does not filter to one hard-coded object class. AVIC must preserve unknown object types and expose their object metadata/type specification rather than discarding them because the current UI lacks a specialized editor.

## 6. Alarm/event processing

Niagara's BACnet event path has distinct layers:
- EventNotification request reception and parsing;
- event/alarm state processing and local alarm record creation/update;
- routing/forwarding through the configured event processor;
- optional BACnet acknowledgement back to the originating device;
- event buffering/deduplication and alarm-state tracking.

BBacnetEventProcessor stores a process identifier used for BACnet event routing. BBacnetAlarmDeviceExt maintains BACnet alarm-device state/association. BEventHandler handles BACnet event notification processing, while BHashedEventBuffer is a dedicated hashed buffer for event processing/deduplication; it is not the same as the COV notification queue.

Confirmed and unconfirmed EventNotification are distinct transport paths. A confirmed notification requires the BACnet confirmed-service response path; unconfirmed notifications do not receive a SimpleACK. Application event processing and protocol acknowledgement must not be coupled such that a local alarm database failure accidentally causes a malformed protocol response, or vice versa.

### Alarm acknowledgement

AckAlarmRequest reconstructs the BACnet process ID, event object identifier and device object identifier from the alarm record's stored facets. It resolves the device's current BACnet address from the device registry; if the address is absent, it does not send an acknowledgement. It derives the acknowledgement timestamp from the alarm record and uses the alarm user, with a station identity fallback if no user is present.

The request also checks the alarm's stored BACnet states requiring acknowledgement. If there are no BACnet states requiring acknowledgement, it completes the local Niagara alarm acknowledgement path without sending an unnecessary BACnet acknowledgement. Otherwise it constructs the BACnet AcknowledgeAlarm service request using the event state, event object, process identifier, timestamp, acknowledging source and device character-set context. This means AVIC cannot implement alarm acknowledgement as just “set local alarm ack=true”: it needs the originating device/object/process/state identity and must send the BACnet acknowledgement when the event requires it.

AVIC acknowledgement must be audited with the authenticated operator identity and exact BACnet event identity. The protocol result and local alarm acknowledgement state must be reconciled explicitly; do not mark remote acknowledgement successful merely because a command was queued.

## 7. AVIC implementation contracts

| Subsystem | Niagara behavior to preserve |
|---|---|
| Trend Log discovery | object types 20/27; Log_DeviceObjectProperty metadata; infer actual record type |
| Remote Trend Log | explicit start/stop, interval validation, COV renew or polling fallback |
| History adapter | typed records, timestamps, status, sequence wrap, range-by-position/time/sequence |
| Schedule discovery | Calendar/Schedule filtering; revision-specific properties; infer from default/PV/weekly/exception |
| Schedule model | weekly periods, exceptions, default/effective values, references and data type |
| Schedule import/export | separate remote import and local BACnet export |
| Configuration discovery | preserve all object types, primary value, description and TypeInfo |
| Alarm receiver | confirmed/unconfirmed event paths, event state and device association |
| Alarm buffer | bounded/deduplicated event processing independent of COV queues |
| Alarm acknowledgement | reconstruct remote event identity, send AcknowledgeAlarm when required, reconcile ACK result |

## 8. Security and ownership boundary for AVIC

- Rust owns canonical histories, schedules, alarms, configuration objects, user-facing managers, validation, audit and command authorization.
- BACnet C Worker performs BACnet service encoding/decoding and protocol I/O only.
- All remote commands require the Rust authorization/authority/lease/fencing path; alarm acknowledgement must not bypass operator identity or audit.
- Discovery is observational. It cannot create or modify Station objects without explicit acceptance and validation.
- No schedule write, history configuration write, alarm ACK or other remote command is enabled merely because Niagara behavior has been documented.
- No Python runtime, scripts, tests or release tooling are introduced.

## 9. Remaining extraction and non-claims

This document does not claim AVIC already implements Niagara-equivalent BACnet Trend Log import, schedule import/export, configuration discovery, event notification processing or remote alarm acknowledgement. The inspected classes establish the behavior and data contracts. Remaining source work includes complete ScheduleSupport4/0 encoding details, every EventNotification transition and alarm-state mapping, Trend Log Multiple record decoding edge cases, and exact error/retry behavior for remote history COV resubscription.

