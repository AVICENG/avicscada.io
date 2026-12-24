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

function displayValue(value) {
  return value === null || value === undefined ? "—"
    : typeof value === "string" ? value : String(value);
}

export function bacnetPointManagerRow(point, sample) {
  const value = sample?.value ?? sample ?? null;
  const quality = sample?.quality || (sample ? "unknown" : "no-runtime-sample");
  const writablePresentValue = point?.access === "read_write"
    && Number(point?.property_id) === 85
    && (point?.array_index === null || point?.array_index === undefined);
  const objectType = Number(point?.object_type);
  const priorityArrayManagedOutput = [1, 4, 14].includes(objectType);
  const priorityArrayCheckedValue = [2, 5, 19].includes(objectType)
    && point?.priority_array_checked === true;
  // Keep the command surface fail-closed: only BACnet output objects with
  // intrinsic Priority_Array semantics, or value objects with a completed
  // live Priority_Array check, may be presented as writable.
  const writeStatus = !writablePresentValue ? "readonly"
    : priorityArrayManagedOutput ? "Writable · Priority Array managed"
    : [2, 5, 19].includes(objectType)
      ? !priorityArrayCheckedValue ? "readonly"
        : point?.priority_array_used === true ? "Disabled · Priority Array in use"
          : point?.priority_array_used === false ? "Writable · Priority Array absent"
            : "readonly"
      : "readonly";

  return {
    path: point?.path || "—",
    name: point?.name || point?.point_id || "—",
    type: point?.niagara_type || "Not modeled",
    out: displayValue(value),
    enabled: point?.enabled === undefined || point?.enabled === null ? "Not modeled" : String(point.enabled),
    object_id: String(point?.object_type) + ":" + String(point?.object_instance),
    property_id: String(point?.property_id ?? "—"),
    array_index: point?.array_index === null || point?.array_index === undefined
      ? "—" : String(point.array_index),
    tuning_policy: point?.tuning_policy || "Not modeled",
    // Niagara Data Type is BACnet ASN metadata; AVIC PointValueType.scalar
    // is not an ASN type and must not be presented as one.
    data_type: point?.asn_type === undefined || point?.asn_type === null
      ? "Not modeled" : String(point.asn_type),
    read_status: String(quality),
    write_status: writeStatus,
    device_facets: "Not modeled",
    facets: point?.bacnet_facets || point?.facets || "Not modeled",
    conversion: "Not modeled",
    read_value: displayValue(value),
    write_value: "Not modeled",
    fault_cause: point?.fault_cause || "Not modeled",
  };
}
