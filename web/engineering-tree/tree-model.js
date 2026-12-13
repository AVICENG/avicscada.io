/* Pure Navigator model helpers. No DOM, network or runtime ownership. */
export const iconFor = (kind) => ({project:"▣",applications_folder:"▤",application:"▣",station:"▦",networks_folder:"⌘",network:"⌁",driver_instance:"⚙",device:"▣",points_folder:"◉",virtual_points_folder:"◉",derived_points_folder:"∑",point:"●",fbd_folder:"◇",pages_folder:"▤",page:"▧",blocks_folder:"▦",block:"▧",connections_folder:"⇄",connection:"↔",discovery_inbox_folder:"⌕",discovery_observation:"◌"})[kind] || "·";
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
