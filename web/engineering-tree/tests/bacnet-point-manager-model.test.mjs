import assert from "node:assert/strict";
import test from "node:test";

import {
  BACNET_POINT_MANAGER_COLUMNS,
  bacnetPointManagerColumnIds,
  bacnetPointManagerCanWrite,
  bacnetPointManagerWithPriorityArrayProbe,
  bacnetPointManagerObjectIdentity,
  bacnetPointManagerSampleValue,
  bacnetPointManagerRow,
} from "../bacnet-point-manager-model.js";

test("Point Manager keeps Niagara's 18-column order and field names", () => {
  assert.deepEqual(BACNET_POINT_MANAGER_COLUMNS.map(column => column.label), [
    "Path", "Name", "Type", "Out", "Enabled", "Object ID", "Property",
    "Index", "Tuning Policy", "Data Type (ASN)", "Read Status", "Write Status",
    "Device Facets", "Facets", "Conversion", "Read Value", "Write Value",
    "Fault Cause",
  ]);
  assert.equal(bacnetPointManagerColumnIds().length, 18);
  assert.equal(new Set(bacnetPointManagerColumnIds()).size, 18);
});

test("Station projection binds live Runtime value and canonical ProxyExt identity", () => {
  const row = bacnetPointManagerRow({
    point_id: "zone.temp",
    name: "Zone Temperature",
    path: "station/station-a/points/zone.temp",
    object_type: 0,
    object_instance: 4,
    property_id: 85,
    array_index: null,
    point_scalar: "f32",
    point_dimension: "temperature",
    unit_code: "degC",
    access: "read_write",
    write_priority: 8,
  }, { value: 21.75, quality: "good" });

  assert.equal(row.name, "Zone Temperature");
  assert.equal(row.object_id, "Analog Input 0:4");
  assert.equal(row.property_id, "85");
  assert.equal(row.tuning_policy, "None");
  assert.equal(row.data_type, "Not modeled");
  assert.equal(row.out, "21.75");
  assert.equal(row.read_value, "21.75");
  assert.equal(row.read_status, "good");
  assert.equal(row.write_status, "readonly");
  assert.equal(row.facets, "Not configured");
  assert.equal(row.fault_cause, "—");
});

test("Point Manager projects persisted Niagara ProxyExt and ControlPoint metadata", () => {
  const row = bacnetPointManagerRow({
    id: "ahu.supply-temp",
    name: "Supply Temperature",
    access: "read_only",
    bacnet_proxy: {
      device_instance: 12001,
      object_type: 0,
      object_instance: 7,
      property_id: 85,
      array_index: null,
      enabled: false,
      tuning_policy_name: "SlowPoll",
      asn_type: 4,
      niagara_type: "BNumericPoint",
      facets: { units: "degC", precision: 1 },
      device_facets: [{ property_id: 117, value: "degreesCelsius" }],
      conversion: { kind: "linear", scale: 1.8, offset: 32 },
    },
  }, { value: 21.5, quality: "good" });

  assert.equal(row.type, "BNumericPoint");
  assert.equal(row.enabled, "false");
  assert.equal(row.tuning_policy, "SlowPoll");
  assert.equal(row.data_type, "Real (4)");
  assert.equal(row.facets, JSON.stringify({ units: "degC", precision: 1 }));
  assert.equal(row.device_facets, JSON.stringify([{ property_id: 117, value: "degreesCelsius" }]));
  assert.equal(row.conversion, JSON.stringify({ kind: "linear", scale: 1.8, offset: 32 }));
});

test("unmodeled Niagara fields remain explicit and are never fabricated", () => {
  const row = bacnetPointManagerRow({
    point_id: "zone.temp",
    object_type: 0,
    object_instance: 4,
    property_id: 85,
    point_scalar: "f32",
    access: "read_write",
  }, null);

  assert.equal(row.enabled, "Not modeled");
  assert.equal(row.device_facets, "Not available");
  assert.equal(row.conversion, "None");
  assert.equal(row.write_value, "—");
  assert.equal(row.read_value, "—");
  assert.equal(row.read_status, "no-runtime-sample");
  assert.equal(row.write_status, "readonly");
  assert.equal(row.fault_cause, "—");
});

test("only whole Present_Value proxies with verified write access are commandable", () => {
  const base = {
    point_id: "zone.temp",
    object_type: 0,
    object_instance: 4,
    point_scalar: "f32",
    access: "read_write",
  };
  assert.equal(bacnetPointManagerRow({ ...base, property_id: 85 }, null).write_status, "readonly");
  assert.equal(bacnetPointManagerRow({ ...base, property_id: 77 }, null).write_status, "readonly");
  assert.equal(bacnetPointManagerRow({ ...base, property_id: 85, array_index: 1 }, null).write_status, "readonly");
  assert.equal(bacnetPointManagerRow({ ...base, property_id: 85, access: "read_only" }, null).write_status, "readonly");
});

test("Point Manager reads BACnet identity from the canonical nested Station ProxyExt", () => {
  const row = bacnetPointManagerRow({
    id: "ahu.supply-temp",
    name: "Supply Temperature",
    revision: 3,
    access: "read_write",
    bacnet_proxy: {
      device_instance: 12001,
      object_type: 2,
      object_instance: 7,
      property_id: 85,
      array_index: null,
      write_priority: 8,
    },
  }, { value: 18.5, quality: "good" });

  assert.equal(row.name, "Supply Temperature");
  assert.equal(row.object_id, "Analog Value 2:7");
  assert.equal(row.property_id, "85");
  assert.equal(row.array_index, "—");
  assert.equal(row.out, "18.5");
  // No live Priority_Array evidence is supplied: canonical access alone
  // must never enable a BACnet command.
  assert.equal(row.write_status, "readonly");
});

test("Point Manager displays only Station-confirmed lastWriteValue and clears it after relinquish", () => {
  const point = {
    bacnet_proxy: { object_type: 1, object_instance: 7, property_id: 85 },
    access: "read_write",
  };
  const written = bacnetPointManagerRow(point, {
    point_id: "ahu.output",
    value: { value: 24.5, quality: "good", status_flags: 0 },
    last_write_value: { kind: "real", value: 22.0 },
  });
  assert.equal(written.read_value, "24.5");
  assert.equal(written.write_value, "22");

  const relinquished = bacnetPointManagerRow(point, {
    point_id: "ahu.output",
    value: { value: 24.5, quality: "good", status_flags: 0 },
    last_write_value: null,
  });
  assert.equal(relinquished.write_value, "—");
});

test("Point Manager displays Niagara PropertyInfo and ASN enumeration labels", () => {
  const row = bacnetPointManagerRow({
    bacnet_proxy: {
      object_type: 0,
      object_instance: 3,
      property_id: 85,
      property_name: "Present_Value",
      asn_type: 4,
    },
  }, null);
  assert.equal(row.object_id, "Analog Input 0:3");
  assert.equal(row.property_id, "Present_Value (85)");
  assert.equal(row.data_type, "Real (4)");
});

test("Point Manager maps BACnet Status_Flags.FAULT without inventing a fault detail", () => {
  const faulted = bacnetPointManagerRow({
    bacnet_proxy: { object_type: 0, object_instance: 1, property_id: 85 },
  }, { value: 21, quality: "bad", status_flags: 0x02 });
  assert.equal(faulted.fault_cause, "BACnet Status_Flags.FAULT");

  const badWithoutFaultFlag = bacnetPointManagerRow({
    bacnet_proxy: { object_type: 0, object_instance: 1, property_id: 85 },
  }, { value: 21, quality: "bad", status_flags: 0 });
  assert.equal(badWithoutFaultFlag.fault_cause,
    "Bad quality; specific cause not supplied");
});

test("PointValueType scalar is not mislabeled as Niagara BACnet ASN metadata", () => {
  const row = bacnetPointManagerRow({
    point_id: "zone.temp",
    point_scalar: "f32",
    property_id: 85,
  }, null);
  assert.equal(row.data_type, "Not modeled");
});

test("Point Manager does not reinterpret AVIC priority, units or quality as Niagara fields", () => {
  const row = bacnetPointManagerRow({
    point_id: "zone.temp",
    property_id: 85,
    write_priority: 8,
    point_dimension: "temperature",
    unit_code: "degC",
  }, { value: 21.5, quality: "bad" });
  assert.equal(row.tuning_policy, "None");
  assert.equal(row.facets, "Not configured");
  assert.equal(row.fault_cause, "Bad quality; specific cause not supplied");
  assert.equal(row.read_status, "bad");
});

test("Niagara output objects use Priority_Array directly while value objects require a live check", () => {
  const base = {
    point_id: "ahu.ao",
    property_id: 85,
    access: "read_write",
    array_index: null,
  };
  assert.equal(
    bacnetPointManagerRow({ ...base, object_type: 1 }, null).write_status,
    "Writable · Priority Array managed",
  );
  assert.equal(
    bacnetPointManagerRow({ ...base, object_type: 2 }, null).write_status,
    "readonly",
  );
  assert.equal(
    bacnetPointManagerRow({ ...base, object_type: 2, priority_array_checked: false, priority_array_used: false }, null).write_status,
    "readonly",
  );
  assert.equal(
    bacnetPointManagerRow({ ...base, object_type: 2, priority_array_checked: true }, null).write_status,
    "readonly",
  );
  assert.equal(
    bacnetPointManagerRow({ ...base, object_type: 2, priority_array_checked: true, priority_array_supported: true }, null).write_status,
    "readonly",
    "boolean capability without explicit state is insufficient",
  );
  assert.equal(
    bacnetPointManagerRow({ ...base, object_type: 2, priority_array_checked: true, priority_array_supported: true, priority_array_state: "absent" }, null).write_status,
    "readonly",
    "state and supported flag must agree",
  );
  assert.equal(
    bacnetPointManagerRow({ ...base, object_type: 2, priority_array_checked: true, priority_array_supported: false }, null).write_status,
    "readonly",
  );
});


test("Point Manager write affordance follows the fail-closed Priority_Array status", () => {
  assert.equal(bacnetPointManagerCanWrite({ write_status: "readonly" }), false);
  assert.equal(bacnetPointManagerCanWrite({ write_status: "Disabled · Priority Array in use" }), false);
  assert.equal(bacnetPointManagerCanWrite({ write_status: "Not modeled" }), false);
  assert.equal(bacnetPointManagerCanWrite({ write_status: "Writable · Priority Array managed" }), true);
  assert.equal(bacnetPointManagerCanWrite({ write_status: "Writable · Priority Array absent" }), true);
  assert.equal(bacnetPointManagerCanWrite(null), false);
});


test("Priority_Array probe resolves identity from canonical nested BacnetProxyExt", () => {
  const point = {
    point_id: "ahu.output",
    access: "read_write",
    bacnet_proxy: {
      device_instance: 12001,
      object_type: 2,
      object_instance: 7,
      property_id: 85,
      array_index: null,
      write_priority: 8,
    },
  };
  assert.deepEqual(bacnetPointManagerObjectIdentity(point), {
    object_type: 2,
    object_instance: 7,
  });
  const present = bacnetPointManagerWithPriorityArrayProbe(point, {
    object_type: 2,
    object_instance: 7,
    supported: true,
    state: "present",
  });
  assert.equal(present.priority_array_state, "present");
  assert.equal(bacnetPointManagerRow(present, null).write_status,
    "Writable · Priority Array managed");
  const unrelated = bacnetPointManagerWithPriorityArrayProbe(point, {
    object_type: 2,
    object_instance: 8,
    supported: true,
    state: "present",
  });
  assert.equal(unrelated, point);
});

test("Priority_Array probe never treats an unreadable array as absent", () => {
  const point = { object_type: 2, object_instance: 7, access: "read_write", property_id: 85 };
  const failed = bacnetPointManagerWithPriorityArrayProbe(point, {
    object_type: 2, object_instance: 7, supported: false,
  });
  assert.equal(bacnetPointManagerRow(failed, null).write_status, "readonly");

  const legacyPresent = bacnetPointManagerWithPriorityArrayProbe(point, {
    object_type: 2, object_instance: 7, supported: true,
  });
  assert.equal(legacyPresent.priority_array_state, "unknown");
  assert.equal(bacnetPointManagerRow(legacyPresent, null).write_status, "readonly");
  const present = bacnetPointManagerWithPriorityArrayProbe(point, {
    object_type: 2, object_instance: 7, supported: true, state: "present",
  });
  assert.equal(
    bacnetPointManagerRow(present, null).write_status,
    "Writable · Priority Array managed",
  );
  assert.equal(
    bacnetPointManagerWithPriorityArrayProbe(point, {
      object_type: 2, object_instance: 8, supported: true,
    }),
    point,
    "a probe for another object must not be applied",
  );
});

test("Priority_Array is absent only on the explicit BACnet unknownProperty response", () => {
  const point = { object_type: 2, object_instance: 7, access: "read_write", property_id: 85 };
  const absent = bacnetPointManagerWithPriorityArrayProbe(point, {
    object_type: 2, object_instance: 7, supported: false,
    state: "absent", error_class: 2, error_code: 32,
  });
  assert.equal(absent.priority_array_state, "absent");
  assert.equal(bacnetPointManagerRow(absent, null).write_status,
    "Writable · Priority Array absent");

  for (const probe of [
    { state: "unknown" },
    { state: undefined },
    { state: "absent", error_class: 2, error_code: 31 },
    { state: "absent", error_class: 1, error_code: 32 },
    { state: "absent" },
    { state: "present", supported: false },
  ]) {
    const failed = bacnetPointManagerWithPriorityArrayProbe(point, {
      object_type: 2, object_instance: 7, supported: false, ...probe,
    });
    assert.equal(failed.priority_array_state, "unknown");
    assert.equal(bacnetPointManagerRow(failed, null).write_status, "readonly");
  }
});

test("unsupported BACnet object types never appear writable in the Point Manager", () => {
  const base = {
    point_id: "input.temperature",
    property_id: 85,
    access: "read_write",
    array_index: null,
  };
  for (const objectType of [0, 3, 10, 13, 17, 20, 999]) {
    assert.equal(
      bacnetPointManagerRow({ ...base, object_type: objectType }, null).write_status,
      "readonly",
      "object type " + objectType + " must fail closed",
    );
  }
});


test("Runtime sample extraction preserves BACnet NULL instead of returning the envelope", () => {
  assert.equal(bacnetPointManagerSampleValue({ value: null, quality: "good" }), null);
  assert.equal(bacnetPointManagerSampleValue({ value: 0, quality: "good" }), 0);
  assert.equal(bacnetPointManagerSampleValue({ value: false, quality: "good" }), false);
  assert.equal(bacnetPointManagerSampleValue(null), null);
  assert.equal(bacnetPointManagerSampleValue(undefined), null);
});

test("Point Manager preserves a real BACnet NULL Runtime value", () => {
  const row = bacnetPointManagerRow({
    point_id: "zone.override",
    name: "Zone Override",
    object_type: 2,
    object_instance: 4,
    property_id: 85,
    access: "read_only",
  }, { value: null, quality: "good" });

  assert.equal(row.out, "—");
  assert.equal(row.read_value, "—");
  assert.equal(row.read_status, "good");
});
