/* Navigator row renderer. State and interaction handlers are injected by tree.js. */
import { iconFor } from "./tree-model.js";
export function createTreeNodeRow(node, depthContainer, { state, showContextMenu, selectNode, toggleNode, updateNodeLive }) {
  const wrap = document.createElement("div");
  const row = document.createElement("div");
  row.className = "tree-row";
  row.setAttribute("role","treeitem");
  row.tabIndex = 0;
  row.setAttribute("aria-haspopup","menu");
  row.dataset.nodeId = node.node_id;
  row.setAttribute("aria-expanded", node.has_children ? "false" : "true");
  const twisty = document.createElement("span"); twisty.className = "twisty"; twisty.textContent = node.has_children ? "▸" : "";
  if (node.has_children) {
    twisty.setAttribute("role", "button");
    twisty.tabIndex = 0;
    twisty.setAttribute("aria-label", `Expand ${node.display_name}`);
    twisty.setAttribute("aria-expanded", "false");
  }
  const icon = document.createElement("span"); icon.className = "node-icon"; icon.textContent = iconFor(node.kind);
  const name = document.createElement("span"); name.className = "node-name"; name.textContent = node.display_name;
  const originBadge = node.kind === "device" ? document.createElement("span") : null;
  if (originBadge) {
    originBadge.className = "device-origin-badge";
    originBadge.textContent = ({simulator:"SIM",real_device:"REAL",unknown:"UNKNOWN"})[node.device_origin || "unknown"] || "UNKNOWN";
    originBadge.dataset.origin = node.device_origin || "unknown";
    originBadge.title = "Provenance from trusted Host Worker profile";
  }
  const live = document.createElement("span"); live.className = "node-live";
  const menuButton = document.createElement("button"); menuButton.type="button"; menuButton.className="tree-row-menu"; menuButton.textContent="⋮"; menuButton.title=`Действия: ${node.display_name}`; menuButton.setAttribute("aria-label",`Действия: ${node.display_name}`); menuButton.setAttribute("aria-haspopup","menu");
  row.append(twisty,icon,name); if (originBadge) row.append(originBadge); row.append(live,menuButton);
  menuButton.addEventListener("click", event => { event.stopPropagation(); showContextMenu(node,row,event.clientX,event.clientY); });
  menuButton.addEventListener("keydown", event => event.stopPropagation());
  row.addEventListener("contextmenu", event => { event.preventDefault(); showContextMenu(node,row,event.clientX,event.clientY); });
  row.addEventListener("keydown", async event => {
    if (event.key === "Enter" || event.key === " ") { event.preventDefault(); selectNode(node,row); if (node.has_children) await toggleNode(node,wrap,row,twisty); }
    else if (event.key === "ArrowRight" && node.has_children) { event.preventDefault(); if (!state.expanded.has(node.node_id)) await toggleNode(node,wrap,row,twisty); }
    else if (event.key === "ArrowLeft" && state.expanded.has(node.node_id)) { event.preventDefault(); await toggleNode(node,wrap,row,twisty); }
    else if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) { event.preventDefault(); const r=row.getBoundingClientRect(); showContextMenu(node,row,r.left+Math.min(r.width,180),r.bottom); }
  });
  // Match Workbench tree semantics: selecting an object must not collapse
  // its branch. Expansion is an explicit action on the disclosure control.
  row.addEventListener("click", () => selectNode(node, row));
  twisty.addEventListener("click", async (event) => {
    event.stopPropagation();
    if (node.has_children) await toggleNode(node, wrap, row, twisty);
  });
  twisty.addEventListener("keydown", async (event) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      if (node.has_children) await toggleNode(node, wrap, row, twisty);
    }
  });
  wrap.append(row);
  const children = document.createElement("div"); children.className = "tree-children"; children.hidden = true; children.setAttribute("role","group");
  wrap.append(children);
  depthContainer.append(wrap);
  state.nodes.set(node.node_id,node);
  updateNodeLive(node, live);
  return {wrap,row,children,twisty,live};
}
export function updateTreeNodeLive(node, element, state) {
  const match = node.node_id.match(/^point\/([^/]+)\/([^/]+)\/(.+)$/);
  if (!match) return;
  const runtime = state.runtimeByStation.get(`${match[1]}::${match[2]}`);
  const entry = runtime?.points?.find(p => p.point_id === match[3]);
  const value = entry?.value;
  if (value && value.value !== null && value.value !== undefined) element.textContent = `${value.value} ${value.quality || ""}`;
  else if (value) element.textContent = value.quality || "—";
  else if (runtime) element.textContent = "нет выборки";
}
