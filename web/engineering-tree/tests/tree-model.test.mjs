import assert from "node:assert/strict";
import test from "node:test";
import { iconFor } from "../tree-model.js";

test("Navigator renders real Niagara Station branches and service nodes", () => {
  const kinds = [
    "services_folder", "service", "alarm_service", "backup_service",
    "role_service", "user_service", "authentication_service", "history_service",
    "search_service", "tag_dictionary_service", "template_service", "web_service",
    "networks_folder", "network", "bacnet_network", "modbus_network", "bacnet_device_folder", "snmp_network", "snmp_device_folder", "modbus_async_network", "modbus_async_device_folder", "driver_instance", "device", "point",
    "apps_folder", "graphics_folder", "web_site", "web_folder", "web_page", "schedule_folder", "schedule", "px_view"
  ];
  for (const kind of kinds) {
    assert.notEqual(iconFor(kind), "·", `Navigator kind ${kind} must have a dedicated icon`);
  }
});
