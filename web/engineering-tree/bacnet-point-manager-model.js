// Niagara 4.7 Point Manager projection over AVIC's canonical Station Point
// and Runtime sample. Missing model fields stay explicit; never infer them
// from BACnet discovery cache or UI state.
export const BACNET_POINT_MANAGER_COLUMNS = [
  { id: "path", label: "Path", visible: false },
  { id: "name", label: "Name", visible: true },
  { id: "type", label: "Type", visible: false },
  { id: "out", label: "Value", visible: true },
  { id: "enabled", label: "Enabled", visible: false },
  { id: "object_id", label: "Object ID", visible: true },
  { id: "property_id", label: "Property", visible: true },
  { id: "array_index", label: "Index", visible: true },
  { id: "tuning_policy", label: "Tuning", visible: false },
  { id: "data_type", label: "ASN Type", visible: false },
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

function scalarLabel(value) {
  return ({
    bool: "Boolean",
    i32: "Int32",
    i64: "Int64",
    u32: "UInt32",
    u64: "UInt64",
    f32: "Float32",
    f64: "Float64",
    string: "String",
  })[String(value || "")] || String(value || "—");
}

function displayValue(value) {
  return value === null || value === undefined ? "—"
    : typeof value === "string" ? value : String(value);
}

export function bacnetPointManagerRow(point, sample) {
  const value = sample?.value ?? sample ?? null;
  const quality = sample?.quality || (sample ? "unknown" : "no-runtime-sample");
  const scalar = scalarLabel(point?.point_scalar);
  const writablePresentValue = point?.access === "read_write"
    && Number(point?.property_id) === 85
    && (point?.array_index === null || point?.array_index === undefined);
  const healthy = quality === "ok" || quality === "good";
  const proxyPriority = Number.isInteger(point?.write_priority)
    && point.write_priority >= 1 && point.write_priority <= 16
    ? "Priority " + String(point.write_priority) : "Not modeled";

  return {
    path: point?.path || "—",
    name: point?.name || point?.point_id || "—",
    type: point?.niagara_type || "Not modeled",
    out: displayValue(value),
    enabled: "Not modeled",
    object_id: String(point?.object_type) + ":" + String(point?.object_instance),
    property_id: String(point?.property_id ?? "—"),
    array_index: point?.array_index === null || point?.array_index === undefined
      ? "—" : String(point.array_index),
    tuning_policy: proxyPriority,
    data_type: scalar,
    read_status: String(quality),
    write_status: writablePresentValue
      ? "Writable · Priority Array verified" : "readonly",
    device_facets: "Not modeled",
    facets: String(point?.point_dimension || "—") + " · " + String(point?.unit_code || "—"),
    conversion: "Not modeled",
    read_value: displayValue(value),
    write_value: "Not modeled",
    fault_cause: healthy || quality === "no-runtime-sample" ? "—" : String(quality),
  };
}
