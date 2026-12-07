const $ = (id) => document.getElementById(id);
const state = { projectId: "", selected: null, runtimeByStation: new Map(), expanded: new Set(), nodes: new Map() };
const iconFor = (kind) => ({project:"▣",applications_folder:"▤",application:"▣",station:"▦",networks_folder:"⌘",network:"⌁",driver_instance:"⚙",device:"▣",points_folder:"◉",virtual_points_folder:"◉",derived_points_folder:"∑",point:"●",fbd_folder:"◇",pages_folder:"▤",page:"▧",blocks_folder:"▦",block:"▧",connections_folder:"⇄",connection:"↔",discovery_inbox_folder:"⌕",discovery_observation:"◌"})[kind] || "·";
const labelFor = (kind) => String(kind || "object").replaceAll("_"," ");
function setStatus(message, connected = null) {
  $("status-message").textContent = message;
  if (connected !== null) {
    $("connection-state").textContent = connected ? "Rust API подключён" : "Нет соединения";
    $("connection-state").classList.toggle("connected", connected);
  }
}
function apiUrl(path) { return path; }
async function getJson(path) {
  const response = await fetch(apiUrl(path), { method:"GET", credentials:"same-origin", headers:{ "Accept":"application/json" }, cache:"no-store" });
  if (!response.ok) {
    const detail = await response.text().catch(() => "");
    const error = new Error(detail || `HTTP ${response.status}`);
    error.status = response.status;
    throw error;
  }
  return response.json();
}
function makeTreeUrl(parentId, offset = 0) {
  const q = new URLSearchParams({ parent_id:parentId, offset:String(offset), limit:"100" });
  return `/api/v1/projects/${encodeURIComponent(state.projectId)}/tree/children?${q}`;
}
function createNodeRow(node, depthContainer) {
  const wrap = document.createElement("div");
  const row = document.createElement("div");
  row.className = "tree-row";
  row.setAttribute("role","treeitem");
  row.dataset.nodeId = node.node_id;
  row.setAttribute("aria-expanded", node.has_children ? "false" : "true");
  const twisty = document.createElement("span"); twisty.className = "twisty"; twisty.textContent = node.has_children ? "▸" : "";
  const icon = document.createElement("span"); icon.className = "node-icon"; icon.textContent = iconFor(node.kind);
  const name = document.createElement("span"); name.className = "node-name"; name.textContent = node.display_name;
  const live = document.createElement("span"); live.className = "node-live";
  row.append(twisty,icon,name,live);
  row.addEventListener("click", async () => {
    selectNode(node, row);
    if (node.has_children) await toggleNode(node, wrap, row, twisty);
  });
  wrap.append(row);
  const children = document.createElement("div"); children.className = "tree-children"; children.hidden = true; children.setAttribute("role","group");
  wrap.append(children);
  depthContainer.append(wrap);
  state.nodes.set(node.node_id,node);
  updateNodeLive(node, live);
  return {wrap,row,children,twisty,live};
}
function updateNodeLive(node, element) {
  const match = node.node_id.match(/^point\/([^/]+)\/([^/]+)\/(.+)$/);
  if (!match) return;
  const runtime = state.runtimeByStation.get(`${match[1]}::${match[2]}`);
  const entry = runtime?.points?.find(p => p.point_id === match[3]);
  const value = entry?.value;
  if (value && value.value !== null && value.value !== undefined) element.textContent = `${value.value} ${value.quality || ""}`;
  else if (value) element.textContent = value.quality || "—";
  else if (runtime) element.textContent = "нет выборки";
}
async function loadChildren(parentId, container) {
  container.replaceChildren();
  let offset = 0;
  let total = 0;
  const appendPage = async () => {
    const page = await getJson(makeTreeUrl(parentId,offset));
    total = page.total;
    for (const node of page.nodes) createNodeRow(node,container);
    offset += page.nodes.length;
    if (offset >= total || page.nodes.length === 0) more.remove();
    else more.hidden = false;
  };
  const more = document.createElement("button");
  more.className = "secondary-button"; more.type = "button"; more.textContent = "Загрузить ещё"; more.hidden = true;
  more.addEventListener("click", async () => {
    more.disabled = true;
    try { await appendPage(); }
    catch (error) { showError(error); }
    finally { more.disabled = false; }
  });
  container.append(more);
  await appendPage();
}
async function toggleNode(node, wrap, row, twisty) {
  const children = wrap.querySelector(":scope > .tree-children");
  if (!children.hidden) { children.hidden=true; row.setAttribute("aria-expanded","false"); twisty.textContent="▸"; state.expanded.delete(node.node_id); return; }
  if (!children.dataset.loaded) {
    try { await loadChildren(node.node_id,children); children.dataset.loaded="true"; }
    catch (error) { showError(error); return; }
  }
  children.hidden=false; row.setAttribute("aria-expanded","true"); twisty.textContent="▾"; state.expanded.add(node.node_id);
}
function selectNode(node,row) {
  document.querySelectorAll(".tree-row.selected").forEach(el=>el.classList.remove("selected"));
  row.classList.add("selected");
  state.selected=node;
  $("detail-title").textContent=node.display_name;
  $("detail-subtitle").textContent=labelFor(node.kind);
  $("current-path").textContent=node.display_name;
  $("refresh-runtime").disabled=node.kind!=="station";
  renderNodeDetails(node);
  renderInspector(node);
}
function addMeta(container, entries) {
  const dl=document.createElement("dl"); dl.className="meta-grid";
  for (const [key,value] of entries) {
    const dt=document.createElement("dt");dt.textContent=key;
    const dd=document.createElement("dd");dd.textContent=value===null||value===undefined?"—":String(value);
    dl.append(dt,dd);
  }
  container.append(dl);
}
function renderInspector(node) {
  const host=$("inspector-content");host.replaceChildren();
  const dl=document.createElement("dl");dl.className="meta-grid";
  const entries=[["Name",node.display_name],["Type",node.kind],["Node ID",node.node_id],["Parent",node.parent_id],["Revision",node.object_revision],["State",node.config_state]];
  for(const [key,value] of entries){const dt=document.createElement("dt");dt.textContent=key;const dd=document.createElement("dd");dd.textContent=value===null||value===undefined?"—":String(value);dl.append(dt,dd);}
  host.append(dl);
}
function renderNodeDetails(node) {
  const host=$("detail-content");host.replaceChildren();
  const heading=document.createElement("div");heading.className="object-heading";
  const icon=document.createElement("span");icon.className="object-icon";icon.textContent=iconFor(node.kind);
  const titles=document.createElement("div");const h=document.createElement("h2");h.textContent=node.display_name;
  const p=document.createElement("p");p.textContent=labelFor(node.kind);titles.append(h,p);heading.append(icon,titles);host.append(heading);
  addMeta(host,[["Node ID",node.node_id],["Parent ID",node.parent_id],["Kind",node.kind],["Object revision",node.object_revision],["Project revision",node.project_revision],["Configuration",node.config_state],["Capabilities",(node.capabilities||[]).join(", ")]]);
  if(node.kind==="station") {
    const key=stationKey(node.node_id);
    const cached=key?state.runtimeByStation.get(key):null;
    if(cached) renderRuntime(host,cached);
    else {const note=document.createElement("p");note.className="notice";note.textContent="Runtime ещё не запрошен. Нажмите «Обновить Runtime». Для чтения необходимы engineering.tree.read и engineering.runtime.read.";host.append(note);}
  }
  if(node.kind==="point") {
    const match=node.node_id.match(/^point\/([^/]+)\/([^/]+)\/(.+)$/);
    const runtime=match?state.runtimeByStation.get(`${match[1]}::${match[2]}`):null;
    const entry=runtime?.points?.find(p=>p.point_id===match[3]);
    const note=document.createElement("p");note.className="notice";
    if(entry?.value) note.textContent=`Runtime: ${entry.value.value ?? "нет значения"} · Quality: ${entry.value.quality} · Generation: ${entry.value.generation} · Sequence: ${entry.value.sequence}`;
    else note.textContent="Live snapshot отсутствует или ещё не запрошен. Выберите родительскую Station и обновите Runtime.";
    host.append(note);
  }
}
function stationKey(nodeId) {
  const m=nodeId.match(/^application\/([^/]+)\/station\/([^/]+)$/);
  return m?`${m[1]}::${m[2]}`:null;
}
function renderRuntime(host,snapshot) {
  const title=document.createElement("h3");title.className="section-title";title.textContent="Live Runtime Overlay";host.append(title);
  const info=document.createElement("p");info.className="notice";info.textContent=`State: ${snapshot.runtime_state} · Generation: ${snapshot.generation ?? "—"} · Config revision: ${snapshot.application_revision}/${snapshot.station_revision}`;host.append(info);
  const table=document.createElement("table");table.className="runtime-table";
  const thead=document.createElement("thead");const tr=document.createElement("tr");
  for(const text of ["Point ID","Value","Quality","Sequence"]) {const th=document.createElement("th");th.textContent=text;tr.append(th);}
  thead.append(tr);table.append(thead);
  const tbody=document.createElement("tbody");
  for(const point of snapshot.points||[]) {
    const row=document.createElement("tr");
    const id=document.createElement("td");id.textContent=point.point_id;
    const value=document.createElement("td");value.textContent=point.value?.value===null||point.value?.value===undefined?"—":String(point.value.value);
    const quality=document.createElement("td");const badge=document.createElement("span");badge.className=`quality ${point.value?.quality||""}`;badge.textContent=point.value?.quality||"no sample";quality.append(badge);
    const seq=document.createElement("td");seq.textContent=point.value?.sequence===undefined?"—":String(point.value.sequence);
    row.append(id,value,quality,seq);tbody.append(row);
  }
  table.append(tbody);host.append(table);
}
async function refreshRuntime() {
  const node=state.selected;if(!node||node.kind!=="station")return;
  const match=node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)$/);
  if(!match){setStatus("Не удалось определить Station identity");return;}
  const [,appId,stationId]=match;
  setStatus("Чтение Runtime snapshot…");
  try {
    const snapshot=await getJson(`/api/v1/projects/${encodeURIComponent(state.projectId)}/applications/${encodeURIComponent(appId)}/stations/${encodeURIComponent(stationId)}/runtime/points`);
    state.runtimeByStation.set(`${appId}::${stationId}`,snapshot);
    document.querySelectorAll(".tree-row").forEach(row=>{const node=state.nodes.get(row.dataset.nodeId);if(node){const live=row.querySelector(".node-live");if(live)updateNodeLive(node,live);}});
    renderNodeDetails(node);setStatus(`Runtime snapshot получен · Generation ${snapshot.generation ?? "—"}`,true);
  } catch(error) { showError(error); }
}
function showError(error) {
  const status=error.status? `HTTP ${error.status}`: "ошибка соединения";
  setStatus(`${status}: ${error.message}`,false);
  const host=$("detail-content");const note=document.createElement("p");note.className="notice error";note.textContent=`${status}. Проверьте сессию, права доступа и доступность Rust Engineering API.`;host.prepend(note);
}
async function openProject(projectId) {
  state.projectId=projectId.trim();state.selected=null;state.runtimeByStation.clear();state.nodes.clear();state.expanded.clear();
  if(!state.projectId)return;
  $("project-id").value=state.projectId;
  $("tree-root").replaceChildren();$("detail-title").textContent="Property Sheet";$("detail-subtitle").textContent="Project: "+state.projectId;$("current-path").textContent=state.projectId;$("detail-content").replaceChildren();$("inspector-content").replaceChildren();
  setStatus("Загрузка конфигурационного дерева…");
  try {
    const page=await getJson(makeTreeUrl(`project/${state.projectId}`));
    for(const node of page.nodes)createNodeRow(node,$("tree-root"));
    setStatus(`Project ${state.projectId} · ${page.total} корневых узлов`,true);
  } catch(error) { showError(error); }
}
$("project-form").addEventListener("submit",event=>{event.preventDefault();openProject($("project-id").value);});
$("reload-tree").addEventListener("click",()=>openProject(state.projectId));
$("refresh-runtime").addEventListener("click",refreshRuntime);

document.querySelectorAll(".dock-tab").forEach(tab=>tab.addEventListener("click",()=>{
  document.querySelectorAll(".dock-tab").forEach(item=>item.classList.toggle("active",item===tab));
  const palette=tab.dataset.dock==="palette";
  $("nav-dock-content").hidden=palette;
  $("palette-dock-content").hidden=!palette;
}));
$("close-view").addEventListener("click",()=>{
  state.selected=null;
  document.querySelectorAll(".tree-row.selected").forEach(el=>el.classList.remove("selected"));
  $("detail-title").textContent="Property Sheet";
  $("detail-subtitle").textContent="Выберите объект в Nav";
  $("detail-content").innerHTML='<div class="empty-state"><span class="empty-icon">⌖</span><strong>Рабочая область пуста</strong><p>Выберите объект в навигационном дереве, чтобы открыть его Property Sheet.</p></div>';
  $("inspector-content").innerHTML='<div class="empty-state compact"><strong>Нет выбранного объекта</strong><p>Сведения об объекте и его конфигурации.</p></div>';
  $("refresh-runtime").disabled=true;
});
const params=new URLSearchParams(location.search);const initial=params.get("project");
if(initial)openProject(initial);else setStatus("Введите Project ID для подключения к Rust API");