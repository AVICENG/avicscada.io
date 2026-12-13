/* Property Inspector renderer. Receives its host explicitly; no global app state. */
export function renderInspector(host, node) {
  host.replaceChildren();
  const dl = document.createElement("dl");
  dl.className = "meta-grid";
  const entries = [
    ["Name", node.display_name],
    ["Type", node.kind],
    ["Node ID", node.node_id],
    ["Parent", node.parent_id],
    ["Revision", node.object_revision],
    ["State", node.config_state],
    ["Device origin", node.device_origin]
  ];
  for (const [key, value] of entries) {
    const term = document.createElement("dt");
    term.textContent = key;
    const description = document.createElement("dd");
    description.textContent = value === null || value === undefined ? "—" : String(value);
    dl.append(term, description);
  }
  host.append(dl);
}
