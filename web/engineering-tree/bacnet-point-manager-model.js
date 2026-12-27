// Niagara 4.7 Point Manager projection over AVIC's canonical Station Point
// and Runtime sample. Missing model fields stay explicit; never infer them
// from BACnet discovery cache or UI state.
export const BACNET_POINT_MANAGER_COLUMNS = [
  { id: "path", label: "Path", visible: false },
  { id: "name", label: "Name", visible: true },
  { id: "type", label: "Type", visible: false },
  { id: "out", label: "Out", visible: true },
  { id: "enabled", label: "Enabled", visible: false },
  { id: "object_id", label: "Object ID", visible: true },
  { id: "property_id", label: "Property", visible: true },
  { id: "array_index", label: "Index", visible: true },
  { id: "tuning_policy", label: "Tuning Policy", visible: false },
  { id: "data_type", label: "Data Type (ASN)", visible: false },
  { id: "read_status", label: "Read Status", visible: true },
  { id: "write_status", label: "Write Status", visible: true },
  { id: "device_facets", label: "Device Facets", visible: false },
  { id: "facets", label: "Facets", visible: false },
  { id: "conversion", label: "Conversion", visible: false },
  { id: "read_value", label: "Read Value", visible: false },
  { id: "write_value", label: "Write Value", visible: false },
  { id: "fault_cause", label: "Fault Cause", visible: false },
];

export function bacnetPointManagerColumnIds() {
  return BACNET_POINT_MANAGER_COLUMNS.map(column => column.id);
}

export function bacnetPointManagerCanWrite(row) {
  return row?.write_status === "Writable · Priority Array managed"
    || row?.write_status === "Writable · Priority Array absent";
}

export function bacnetPointManagerObjectIdentity(point) {
  const proxy = point?.bacnet_proxy || point || {};
  const objectType = proxy.object_type ?? point?.object_type;
  const objectInstance = proxy.object_instance ?? point?.object_instance;
  const type = Number(objectType);
  const instance = Number(objectInstance);
  if (!Number.isSafeInteger(type) || type < 0 || type >= 64
      || !Number.isSafeInteger(instance) || instance < 0 || instance > 4_194_302) {
    return null;
  }
  return { object_type: type, object_instance: instance };
}

export function bacnetPointManagerWithPriorityArrayProbe(point, probe) {
  const identity = bacnetPointManagerObjectIdentity(point);
  if (!identity || !probe
      || Number(probe.object_type) !== identity.object_type
      || Number(probe.object_instance) !== identity.object_instance
      || typeof probe.supported !== "boolean") {
    return point;
  }
  // Worker state is authoritative only for a successful read (present) or
  // BACnet PROPERTY/UNKNOWN_PROPERTY Error (absent). Legacy false-only
  // responses and all unknown/error outcomes remain non-commandable.
  const state = probe.state;
  if (state === "present" && probe.supported === true) {
    return { ...point, priority_array_checked: true,
      priority_array_supported: true, priority_array_state: "present" };
  }
  // Do not trust a normalized "absent" label by itself. Require the exact
  // BACnet Error evidence emitted by the C Worker for PROPERTY/UNKNOWN_PROPERTY.
  if (state === "absent" && probe.supported === false
      && probe.error_class === 2 && probe.error_code === 32) {
    return { ...point, priority_array_checked: true,
      priority_array_supported: false, priority_array_state: "absent" };
  }
  return { ...point, priority_array_checked: false,
    priority_array_supported: false, priority_array_state: "unknown" };
}

export function bacnetPointManagerSampleValue(sample) {
  if (sample !== null && typeof sample === "object"
      && Object.prototype.hasOwnProperty.call(sample, "value")) {
    return sample.value;
  }
  return sample ?? null;
}

const BACNET_OBJECT_TYPE_NAMES = [
  "Analog Input", "Analog Output", "Analog Value", "Binary Input",
  "Binary Output", "Binary Value", "Calendar", "Command", "Device",
  "Event Enrollment", "File", "Group", "Loop", "Multi-state Input",
  "Multi-state Output", "Notification Class", "Program", "Schedule",
  "Averaging", "Multi-state Value", "Trend Log", "Life Safety Point",
  "Life Safety Zone", "Accumulator", "Pulse Converter", "Event Log",
  "Global Group", "Trend Log Multiple", "Load Control", "Structured View",
  "Access Door", "Timer", "Access Credential", "Access Point", "Access Rights",
  "Access User", "Access Zone", "Credential Data Input", "Network Security",
  "Bitstring Value", "Characterstring Value", "Date Pattern Value",
  "Date Value", "DateTime Pattern Value", "DateTime Value", "Integer Value",
  "Large Analog Value", "Octetstring Value", "Positive Integer Value",
  "Time Pattern Value", "Time Value", "Notification Forwarder", "Alert Enrollment",
  "Channel", "Lighting Output", "Binary Lighting Output", "Network Port",
  "Elevator Group", "Escalator", "Lift", "Staging",
];
const BACNET_ASN_TYPE_NAMES = {
  0: "Null", 1: "Boolean", 2: "Unsigned", 3: "Signed", 4: "Real",
  5: "Double", 6: "Octet String", 7: "Character String", 8: "Bit String",
  9: "Enumerated", 10: "Date", 11: "Time", 12: "Object Identifier",
  "-2": "Array", "-6": "Unknown Proprietary",
};

function displayValue(value) {
  return value === null || value === undefined ? "—"
    : typeof value === "string" ? value : String(value);
}

function displayObjectId(objectType, objectInstance) {
  if (objectType === undefined || objectInstance === undefined) return "—";
  const type = Number(objectType);
  const name = Number.isSafeInteger(type) ? BACNET_OBJECT_TYPE_NAMES[type] : null;
  const id = String(objectType) + ":" + String(objectInstance);
  return name ? name + " " + id : id;
}

function displayAsnType(value) {
  if (value === undefined || value === null) return "Not modeled";
  const name = BACNET_ASN_TYPE_NAMES[String(value)];
  return name ? name + " (" + String(value) + ")" : "ASN " + String(value);
}

export function bacnetPointManagerRow(point, sample) {
  // The Station artifact stores the protocol address in BacnetProxyExt.
  // Accept the canonical nested shape first; the flat fallback is retained
  // only for older already-projected tree payloads.
  const proxy = point?.bacnet_proxy || point || {};
  const objectTypeValue = proxy.object_type ?? point?.object_type;
  const objectInstanceValue = proxy.object_instance ?? point?.object_instance;
  const propertyIdValue = proxy.property_id ?? point?.property_id;
  const arrayIndexValue = proxy.array_index ?? point?.array_index;
  // A BACnet application value of NULL is a real value, not a missing
  // Runtime sample. Nullish coalescing here would incorrectly fall back to
  // the entire sample object and render "[object Object]" in the table.
  const hasRuntimeEnvelope = sample?.value !== null
    && typeof sample?.value === "object"
    && Object.prototype.hasOwnProperty.call(sample.value, "quality");
  const runtimeSample = hasRuntimeEnvelope ? sample.value : sample;
  const value = sample?.value === null && sample?.last_write_value !== undefined
    ? null : bacnetPointManagerSampleValue(runtimeSample);
  const quality = runtimeSample?.quality
    || (sample?.value === null && sample?.last_write_value !== undefined
      ? "no-runtime-sample" : sample ? "unknown" : "no-runtime-sample");
  const statusFlags = Number(runtimeSample?.status_flags ?? 0);
  const lastWriteValue = sample?.last_write_value;
  const formattedWriteValue = lastWriteValue
    && Object.prototype.hasOwnProperty.call(lastWriteValue, "value")
    ? displayValue(lastWriteValue.value) : "—";
  const faultCause = Number.isSafeInteger(statusFlags) && (statusFlags & 0x02) !== 0
    ? "BACnet Status_Flags.FAULT"
    : quality === "bad" ? "Bad quality; specific cause not supplied"
      : quality === "comm_lost" ? "Communication lost" : "—";
  const writablePresentValue = point?.access === "read_write"
    && Number(propertyIdValue) === 85
    && (arrayIndexValue === null || arrayIndexValue === undefined);
  const objectType = Number(objectTypeValue);
  const priorityArrayManagedOutput = [1, 4, 14].includes(objectType);
  const priorityArrayCheckedValue = [2, 5, 19].includes(objectType)
    && point?.priority_array_checked === true
    && ((point?.priority_array_state === "present"
        && point?.priority_array_supported === true)
      || (point?.priority_array_state === "absent"
        && point?.priority_array_supported === false));
  // Keep the command surface fail-closed: only BACnet output objects with
  // intrinsic Priority_Array semantics, or value objects with a completed
  // live Priority_Array check, may be presented as writable.
  const writeStatus = !writablePresentValue ? "readonly"
    : priorityArrayManagedOutput ? "Writable · Priority Array managed"
    : [2, 5, 19].includes(objectType)
      ? !priorityArrayCheckedValue ? "readonly"
        : point?.priority_array_state === "absent"
          ? "Writable · Priority Array absent"
          : "Writable · Priority Array managed"
      : "readonly";

  return {
    path: point?.path || "—",
    name: point?.name || point?.point_id || "—",
    type: proxy.niagara_type || point?.niagara_type || "Not modeled",
    out: displayValue(value),
    enabled: proxy.enabled === undefined || proxy.enabled === null ? "Not modeled" : String(proxy.enabled),
    object_id: displayObjectId(objectTypeValue, objectInstanceValue),
    property_id: proxy.property_name
      ? String(proxy.property_name) + " (" + String(propertyIdValue ?? "—") + ")"
      : String(propertyIdValue ?? "—"),
    array_index: arrayIndexValue === null || arrayIndexValue === undefined
      ? "—" : String(arrayIndexValue),
    tuning_policy: proxy.tuning_policy_name || "None",
    // Niagara Data Type is the discovered BACnet ASN type, never AVIC scalar.
    data_type: displayAsnType(proxy.asn_type),
    read_status: String(quality),
    write_status: writeStatus,
    device_facets: proxy.device_facets === undefined || proxy.device_facets === null
      ? "Not available" : displayValue(JSON.stringify(proxy.device_facets)),
    facets: proxy.facets === undefined || proxy.facets === null
      ? "Not configured" : displayValue(JSON.stringify(proxy.facets)),
    conversion: proxy.conversion === undefined || proxy.conversion === null
      ? "None" : displayValue(JSON.stringify(proxy.conversion)),
    read_value: displayValue(value),
    write_value: formattedWriteValue,
    fault_cause: point?.fault_cause || faultCause,
  };
}
