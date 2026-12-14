/* Pure Navigator model helpers. No DOM, network or runtime ownership. */
export const iconFor = (kind) => ({project:"▣",applications_folder:"▤",application:"▣",station:"▦",services_folder:"⚙",service:"⚙",alarm_service:"!",backup_service:"▣",category_service:"◇",job_service:"↻",role_service:"♙",user_service:"♙",authentication_service:"🔒",logging_service:"≋",fox_service:"⇄",hierarchy_service:"⌘",history_service:"▥",audit_history_service:"▤",log_history_service:"▤",program_service:"▶",search_service:"⌕",tag_dictionary_service:"#",template_service:"▦",web_service:"◎",signal_service:"∿",point_list_view_service:"☷",care_import_wizard_service:"⇧",networks_folder:"⌘",network:"⌁",bacnet_network:"⌁",modbus_network:"⌁",bacnet_device_folder:"▤",snmp_network:"⌁",snmp_device_folder:"▤",knx_network:"⌁",knx_device_folder:"▤",modbus_async_network:"⌁",modbus_async_device_folder:"▤",driver_instance:"⚙",modbus_profile:"⌘",modbus_poll_groups_folder:"⌁",modbus_poll_group:"◷",modbus_register_ranges_folder:"▦",modbus_register_range:"▤",snmp_profile:"⌘",snmp_device:"▣",snmp_points_folder:"◉",snmp_point_binding:"●",snmp_tables_folder:"▦",snmp_table:"▤",snmp_trap_profile:"⚑",snmp_export_profile:"⇧",device:"▣",points_folder:"◉",virtual_points_folder:"◉",derived_points_folder:"∑",point:"●",apps_folder:"▤",graphics_folder:"▧",web_site:"◎",web_folder:"▤",web_page:"▧",schedule_folder:"◷",schedules_folder:"◷",schedule:"◷",history_folder:"▥",alarms_folder:"!",events_folder:"⚑",trends_folder:"⌁",users_folder:"♙",roles_folder:"♙",folder:"▤",px_view:"▧",fbd_folder:"◇",pages_folder:"▤",page:"▧",blocks_folder:"▦",block:"▧",connections_folder:"⇄",connection:"↔",discovery_inbox_folder:"⌕",discovery_observation:"◌"})[kind] || "·";
export const labelFor = (kind) => String(kind || "object").replaceAll("_"," ");
export function nodePath(node, nodes) {
  const parts=[node.display_name]; let parent=node.parent_id; let guard=0;
  while(parent && guard++<32) { const item=nodes.get(parent); if(!item) break; parts.unshift(item.display_name); parent=item.parent_id; }
  return parts.join(" / ");
}
export function stationKey(nodeId) {
  const m=nodeId.match(/^application\/([^/]+)\/station\/([^/]+)$/);
  return m? `${m[1]}::${m[2]}` : null;
}
