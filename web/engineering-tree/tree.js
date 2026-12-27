import { bacnetCalendarImportCandidate, bacnetScheduleCalendarCandidates } from "./bacnet-schedule-calendar.js";
import { bacnetRuntimeReadbackBaseline, bacnetRuntimeReadbackMatches, bacnetRuntimeReadbackErrorIsRetryable, bacnetRuntimeSnapshotCanReplace } from "./bacnet-runtime-readback.js";
import { BACNET_POINT_MANAGER_COLUMNS, bacnetPointManagerColumnIds, bacnetPointManagerCanWrite, bacnetPointManagerWithPriorityArrayProbe, bacnetPointManagerObjectIdentity, bacnetPointManagerRow } from "./bacnet-point-manager-model.js";
export { bacnetPointManagerColumnIds };
const $ = (id) => document.getElementById(id);
const state = { accessToken: null, projectId: "", selected: null, runtimeByStation: new Map(), discoveryContexts: new Map(), bacnetPointLearnResults: new Map(), bacnetPointDiscoverResults: new Map(), bacnetPointFacetResults: new Map(), bacnetPointArrayElementResults: new Map(), bacnetPriorityArrayResults: new Map(), bacnetHistoryResults: new Map(), bacnetHistoryDiscoverResults: new Map(), bacnetHistoryArchiveResults: new Map(), bacnetScheduleResults: new Map(), bacnetScheduleDetailResults: new Map(), bacnetScheduleImportResults: new Map(), bacnetCalendarDetailResults: new Map(), bacnetCalendarImportResults: new Map(), bacnetCommandLeases: new Map(), expanded: new Set(), nodes: new Map(), searchActive: false, viewEpoch: 0, selectionEpoch: 0, activeController: null, loadingNodes: new Map(), runtimeRefreshTimer: null, runtimeRefreshInFlight: false, runtimeRefreshPending: false };
const BACNET_LEASE_SESSION_KEY = "avic.engineering.bacnet-command-leases.v1";
function restoreBacnetCommandLeases() {
  try {
    const raw = window.sessionStorage?.getItem(BACNET_LEASE_SESSION_KEY);
    if (!raw) return;
    const records = JSON.parse(raw);
    if (!Array.isArray(records)) return;
    const nowNs = Date.now() * 1_000_000;
    for (const record of records) {
      if (!Array.isArray(record) || record.length !== 2) continue;
      const [key, lease] = record;
      if (typeof key !== "string" || !lease || typeof lease.lease_id !== "string"
          || !lease.lease_id || !Number.isInteger(lease.priority)
          || lease.priority < 1 || lease.priority > 16
          || !Number.isFinite(lease.expires_at_ns) || lease.expires_at_ns <= nowNs) continue;
      state.bacnetCommandLeases.set(key, lease);
    }
  } catch {
    // Storage is only a UI recovery hint. Station remains authoritative.
  }
}
function persistBacnetCommandLeases() {
  try {
    window.sessionStorage?.setItem(
      BACNET_LEASE_SESSION_KEY,
      JSON.stringify([...state.bacnetCommandLeases.entries()])
    );
  } catch {
    // A storage failure must not grant or revoke Station command authority.
  }
}
function forgetBacnetCommandLease(key) {
  state.bacnetCommandLeases.delete(key);
  persistBacnetCommandLeases();
}
restoreBacnetCommandLeases();
const iconFor = (kind) => ({project:"▣",applications_folder:"▤",application:"▣",station:"▦",networks_folder:"⌘",network:"⌁",bacnet_network:"⌁",bacnet_device_folder:"▤",driver_instance:"⚙",device:"▣",points_folder:"◉",schedules_folder:"▦",schedule:"◷",calendar:"▦",notification_class:"♧",event_enrollment:"⚑",trend_log:"▥",virtual_points_folder:"◉",derived_points_folder:"∑",point:"●",fbd_folder:"◇",pages_folder:"▤",page:"▧",blocks_folder:"▦",block:"▧",connections_folder:"⇄",connection:"↔",discovery_inbox_folder:"⌕",discovery_observation:"◌"})[kind] || "·";
const labelFor = (kind) => String(kind || "object").replaceAll("_"," ");
function setStatus(message, connected = null) {
  $("status-message").textContent = message;
  if (connected !== null) {
    $("connection-state").textContent = connected ? "Rust API подключён" : "Нет соединения";
    $("connection-state").classList.toggle("connected", connected);
  }
}
function apiUrl(path) { return path; }
function stopRuntimeAutoRefresh() {
  if (state.runtimeRefreshTimer !== null) {
    window.clearInterval(state.runtimeRefreshTimer);
    state.runtimeRefreshTimer = null;
  }
  state.runtimeRefreshPending = false;
}
function selectedRuntimeIdentity(node) {
  if (!node) return null;
  if (node.kind === "station") {
    const match = node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)$/);
    return match ? { appId: match[1], stationId: match[2] } : null;
  }
  if (node.kind === "point") {
    const match = node.node_id.match(/^point\/([^/]+)\/([^/]+)\/(.+)$/);
    return match ? { appId: match[1], stationId: match[2] } : null;
  }
  if (node.kind === "bacnet_manager" && node.node_id.endsWith("/manager/bacnet-point")) {
    const learned = state.bacnetPointLearnResults.get(node.node_id);
    const context = learned?.context;
    return context?.appId && context?.stationId
      ? { appId: context.appId, stationId: context.stationId }
      : null;
  }
  return null;
}
function startRuntimeAutoRefresh() {
  stopRuntimeAutoRefresh();
  if (!selectedRuntimeIdentity(state.selected)) return;
  void refreshRuntime(true);
  state.runtimeRefreshTimer = window.setInterval(() => {
    if (!selectedRuntimeIdentity(state.selected)) {
      stopRuntimeAutoRefresh();
      return;
    }
    void refreshRuntime(true);
  }, 3000);
}
function beginViewTransition() {
  stopRuntimeAutoRefresh();
  state.activeController?.abort();
  state.activeController = new AbortController();
  state.viewEpoch += 1;
  state.selectionEpoch += 1;
  return state.viewEpoch;
}
function isCurrentView(epoch) { return epoch === state.viewEpoch; }
function isAbortError(error) { return error?.name === "AbortError"; }
function authorizationHeaders(extra = {}) {
  const headers = { "Accept":"application/json", ...extra };
  if (state.accessToken) headers.Authorization = "Bearer " + state.accessToken;
  return headers;
}
function requireLogin(message = "Требуется повторный вход.") {
  stopRuntimeAutoRefresh();
  state.accessToken = null;
  $("login-form").hidden = false;
  $("project-form").hidden = true;
  if ($("logout-button")) $("logout-button").hidden = true;
  $("tree-root").replaceChildren();
  $("login-error").textContent = message;
  setStatus(message, false);
}
async function getJson(path) {
  const response = await fetch(apiUrl(path), { method:"GET", credentials:"same-origin", headers:authorizationHeaders(), cache:"no-store", signal:state.activeController?.signal });
  if (!response.ok) {
    const detail = await response.text().catch(() => "");
    const error = new Error(detail || `HTTP ${response.status}`);
    error.status = response.status;
    if (response.status === 401) requireLogin("Сессия истекла. Войдите снова.");
    throw error;
  }
  return response.json();
}
async function postJson(path, body) {
  const response = await fetch(apiUrl(path), {
    method:"POST",
    credentials:"same-origin",
    headers:authorizationHeaders({ "Content-Type":"application/json" }),
    cache:"no-store",
    signal:state.activeController?.signal,
    body:JSON.stringify(body)
  });
  if (!response.ok) {
    const detail = await response.text().catch(() => "");
    const error = new Error(detail || `HTTP ${response.status}`);
    error.status = response.status;
    if (response.status === 401) requireLogin("Сессия истекла. Войдите снова.");
    throw error;
  }
  return response.status === 204 ? null : response.json();
}
function bacnetRuntimePointsPath(context) {
  return "/api/v1/projects/"+encodeURIComponent(context.projectId)
    +"/applications/"+encodeURIComponent(context.appId)
    +"/stations/"+encodeURIComponent(context.stationId)+"/runtime/points";
}
async function captureBacnetRuntimeBaseline(context, pointId) {
  const key=context.appId+"::"+context.stationId;
  // Always establish the command baseline from a fresh Station snapshot.
  // A cached sample could have been superseded before this command starts.
  const snapshot=await getJson(bacnetRuntimePointsPath(context));
  const baseline=bacnetRuntimeReadbackBaseline(snapshot,pointId);
  if(!baseline) throw new Error("Station Runtime has no sequenced baseline; BACnet command was not sent.");
  state.runtimeByStation.set(key,snapshot);
  return { key, baseline };
}
function applyBacnetRuntimeSnapshot(context, snapshot) {
  const key=context.appId+"::"+context.stationId;
  const previous=state.runtimeByStation.get(key);
  if(!bacnetRuntimeSnapshotCanReplace(previous,snapshot)) return false;
  state.runtimeByStation.set(key,snapshot);
  document.querySelectorAll(".tree-row").forEach(row=>{
    const node=state.nodes.get(row.dataset.nodeId);
    if(!node) return;
    const match=node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)/);
    if(!match || match[1]+"::"+match[2]!==key) return;
    const live=row.querySelector(".node-live");
    if(live) updateNodeLive(node,live);
  });
  const selected=state.selected;
  const pointIdentity=selected?.kind==="point"
    ?selected.node_id.match(/^point\/([^/]+)\/([^/]+)\//):null;
  if(pointIdentity && pointIdentity[1]===context.appId && pointIdentity[2]===context.stationId) {
    renderNodeDetails(selected);
  }
  return true;
}
async function waitForBacnetRuntimeReadback(context, pointId, expectedValue, baseline) {
  const deadline=Date.now()+3000;
  let snapshot=null;
  do {
    try {
      snapshot=await getJson(bacnetRuntimePointsPath(context));
    } catch(error) {
      if(isAbortError(error)) throw error;
      if(!bacnetRuntimeReadbackErrorIsRetryable(error)) {
        return { snapshot, confirmed:false };
      }
      // A transient API/network failure must not end the readback window:
      // Station publication may already be durable while the HTTP request fails.
      await new Promise(resolve=>setTimeout(resolve,100));
      continue;
    }
    if(bacnetRuntimeReadbackMatches(snapshot,pointId,expectedValue,baseline)) {
      return { snapshot, confirmed:true };
    }
    await new Promise(resolve=>setTimeout(resolve,100));
  } while(Date.now()<deadline);
  return { snapshot, confirmed:false };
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
  row.tabIndex = 0;
  row.setAttribute("aria-haspopup","menu");
  row.dataset.nodeId = node.node_id;
  row.setAttribute("aria-expanded", node.has_children ? "false" : "true");
  const twisty = document.createElement("span"); twisty.className = "twisty"; twisty.textContent = node.has_children ? "▸" : "";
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
  const epoch = state.viewEpoch;
  container.replaceChildren();
  let offset = 0;
  let total = 0;
  const appendPage = async () => {
    const page = await getJson(makeTreeUrl(parentId,offset));
    if (!isCurrentView(epoch)) return false;
    total = page.total;
    for (const node of page.nodes) createNodeRow(node,container);
    offset += page.nodes.length;
    container.append(more);
    if (offset >= total || page.nodes.length === 0) more.remove();
    else more.hidden = false;
    return true;
  };
  const more = document.createElement("button");
  more.className = "secondary-button"; more.type = "button"; more.textContent = "Загрузить ещё"; more.hidden = true;
  more.addEventListener("click", async () => {
    more.disabled = true;
    try { await appendPage(); }
    catch (error) { if (!isAbortError(error) && isCurrentView(epoch)) showError(error); }
    finally { more.disabled = false; }
  });
  await appendPage();
}
async function toggleNode(node, wrap, row, twisty) {
  const epoch = state.viewEpoch;
  const children = wrap.querySelector(":scope > .tree-children");
  if (!children.hidden) { children.hidden=true; row.setAttribute("aria-expanded","false"); twisty.textContent="▸"; state.expanded.delete(node.node_id); return; }
  if (!children.dataset.loaded) {
    if (state.loadingNodes.get(node.node_id) === epoch) return;
    state.loadingNodes.set(node.node_id,epoch);
    try {
      await loadChildren(node.node_id,children);
      if (!isCurrentView(epoch)) return;
      children.dataset.loaded="true";
    } catch (error) { if (!isAbortError(error) && isCurrentView(epoch)) showError(error); return; }
    finally { if (state.loadingNodes.get(node.node_id) === epoch) state.loadingNodes.delete(node.node_id); }
  }
  if (!isCurrentView(epoch)) return;
  children.hidden=false; row.setAttribute("aria-expanded","true"); twisty.textContent="▾"; state.expanded.add(node.node_id);
}
async function expandTreeNode(nodeId) {
  const node=state.nodes.get(nodeId);
  const row=Array.from(document.querySelectorAll(".tree-row")).find(item=>item.dataset.nodeId===nodeId);
  if(!node || !row || !node.has_children) return false;
  if(!state.expanded.has(nodeId)) {
    await toggleNode(node,row.parentElement,row,row.querySelector(".twisty"));
  }
  return true;
}
async function revealDiscoveryInbox(projectId,appId,stationId) {
  const applicationNode="application/"+appId;
  const stationNode=applicationNode+"/station/"+stationId;
  await expandTreeNode("project/"+projectId+"/applications");
  await expandTreeNode(applicationNode);
  await expandTreeNode(stationNode);
  await expandTreeNode(stationNode+"/discovery-inbox");
}
function hideContextMenu() {
  const menu=$("tree-context-menu"); menu.hidden=true; menu.replaceChildren();
}
async function copyText(value) {
  try { await navigator.clipboard.writeText(value); setStatus("Скопировано в буфер обмена"); }
  catch (_) {
    const field=document.createElement("textarea"); field.value=value; field.style.position="fixed"; field.style.opacity="0"; document.body.append(field); field.select();
    const ok=document.execCommand("copy"); field.remove(); setStatus(ok?"Скопировано в буфер обмена":"Браузер запретил копирование");
  }
}
function nodePath(node) {
  const parts=[node.display_name]; let parent=node.parent_id; let guard=0;
  while(parent && guard++<32) { const item=state.nodes.get(parent); if(!item) break; parts.unshift(item.display_name); parent=item.parent_id; }
  return parts.join(" / ");
}

async function whoHasBacnetFromManager(node,request) {
  const match=(node.parent_id||"").match(
    /^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/
  );
  if(!match || !node.node_id.endsWith("/manager/bacnet-device-manager")) {
    throw new Error("Не удалось определить BACnetNetwork для Who-Has.");
  }
  const projectId=state.projectId;
  const [,appId,stationId,networkId,driverId]=match;
  const detail=await getJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/networks/"+encodeURIComponent(networkId)
      +"/drivers/"+encodeURIComponent(driverId)
  );
  if(detail.manifest?.protocol!=="bacnet" || detail.driver?.transport?.kind!=="ip") {
    throw new Error("Who-Has разрешён только для BACnet/IP Driver.");
  }
  return postJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/drivers/"+encodeURIComponent(driverId)+"/device-manager/who-has",
    request
  );
}
function addBacnetWhoHasForm(node,host,note) {
  const title=document.createElement("h4");title.textContent="Who-Has · поиск объекта";host.append(title);
  const form=document.createElement("form");form.className="manager-command-form";
  const makeField=(labelText,type,placeholder)=>{
    const label=document.createElement("label");label.className="manager-command-field";
    const caption=document.createElement("span");caption.textContent=labelText;
    const input=document.createElement("input");input.type=type;input.placeholder=placeholder||"";
    if(type==="number")input.min="0";
    label.append(caption,input);form.append(label);return input;
  };
  const objectName=makeField("Object Name","text","Например AHU Supply Fan");
  const objectType=makeField("Object Type","number","0");
  const objectInstance=makeField("Object Instance","number","1");
  const low=makeField("Low Device Instance (optional)","number","");
  const high=makeField("High Device Instance (optional)","number","");
  const window=makeField("Response window (ms)","number","5000");window.value="5000";
  const submit=document.createElement("button");submit.type="submit";
  submit.className="discovery-action";submit.textContent="Who-Has";
  form.append(submit);host.append(form);
  form.addEventListener("submit",async event=>{
    event.preventDefault();
    submit.disabled=true;submit.textContent="Who-Has…";
    try {
      const name=objectName.value.trim();
      const typeText=objectType.value.trim(),instanceText=objectInstance.value.trim();
      const hasType=typeText!=="",hasInstance=instanceText!=="";
      if(name && (hasType||hasInstance))throw new Error("Укажите Object Name либо Object Type + Object Instance.");
      if(!name && !(hasType&&hasInstance))throw new Error("Укажите Object Name либо оба поля Object Identifier.");
      if((low.value.trim()==="")!==(high.value.trim()===""))throw new Error("Low и High Device Instance должны быть указаны вместе.");
      const request={
        object_identifier:!name?{object_type:Number(typeText),object_instance:Number(instanceText)}:null,
        object_name:name||null,
        low_device_instance:low.value.trim()===""?null:Number(low.value),
        high_device_instance:high.value.trim()===""?null:Number(high.value),
        response_window_ms:Number(window.value)
      };
      if(!Number.isSafeInteger(request.response_window_ms))throw new Error("Некорректное окно ответа.");
      const projectId=state.projectId;
      const response=await whoHasBacnetFromManager(node,request);
      if(state.projectId!==projectId)return;
      const result=response.who_has||{};
      const rows=Array.isArray(result.results)?result.results:[];
      const table=document.createElement("table");table.className="driver-detail-table";
      const head=document.createElement("tr");
      for(const label of ["Device Instance","Object Identifier","Object Name","Source Address"]) {
        const th=document.createElement("th");th.textContent=label;head.append(th);
      }
      const thead=document.createElement("thead");thead.append(head);table.append(thead);
      const body=document.createElement("tbody");
      for(const row of rows) {
        const tr=document.createElement("tr");
        const values=[row.device_instance,String(row.object_type)+":"+String(row.object_instance),
          row.object_name,row.source_mac_hex||row.source_address_hex||"—"];
        for(const value of values){const td=document.createElement("td");td.textContent=String(value??"—");tr.append(td);}
        body.append(tr);
      }
      table.append(body);
      const previous=host.querySelector(".bacnet-who-has-results");previous?.remove();
      const resultsHost=document.createElement("div");resultsHost.className="bacnet-who-has-results";
      const summary=document.createElement("p");summary.className="notice";
      summary.textContent="Who-Has: "+String(rows.length)+" I-Have response(s)"
        +(result.truncated?" · result cap reached":"")
        +" · window "+String(result.response_window_ms)+" ms";
      resultsHost.append(summary,table);host.append(resultsHost);
      note.textContent=rows.length?"Who-Has завершён; ответы получены от BACnet устройств."
        :"Who-Has завершён; подходящих I-Have ответов не получено.";
      setStatus("BACnet Who-Has · ответов: "+String(rows.length),true);
    } catch(error) {
      if(!isAbortError(error)){note.textContent="Who-Has не выполнен: "+error.message;setStatus("BACnet Who-Has: "+error.message);}
    } finally {submit.disabled=false;submit.textContent="Повторить Who-Has";}
  });
}

async function changeBacnetDeviceIdsFromManager(node,currentText,targetText,note) {
  const match=(node.parent_id||"").match(
    /^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/
  );
  if(!match || !node.node_id.endsWith("/manager/bacnet-device-manager")) {
    throw new Error("Не удалось определить BACnetNetwork для Change Device ID.");
  }
  const projectId=state.projectId;
  const [,appId,stationId,networkId,driverId]=match;
  const detail=await getJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/networks/"+encodeURIComponent(networkId)
      +"/drivers/"+encodeURIComponent(driverId)
  );
  if(detail.manifest?.protocol!=="bacnet") {
    throw new Error("Change Device ID разрешён только для BACnet Driver.");
  }
  const parseInstances=(text,label)=>{
    const values=text.split(",").map(value=>value.trim()).filter(Boolean);
    if(!values.length) throw new Error(label+": укажите хотя бы один Device Instance.");
    const parsed=values.map(value=>{
      if(!/^(?:0|[1-9]\d{0,6})$/.test(value)) throw new Error(label+": допустимы только целые Device Instance.");
      const number=Number(value);
      if(!Number.isSafeInteger(number)||number>4194302) throw new Error(label+": диапазон 0..4194302.");
      return number;
    });
    if(new Set(parsed).size!==parsed.length) throw new Error(label+": повторяющиеся значения запрещены.");
    return parsed;
  };
  const current_device_instances=parseInstances(currentText,"Текущие ID");
  const new_device_instances=parseInstances(targetText,"Новые ID");
  if(current_device_instances.length!==new_device_instances.length) {
    throw new Error("Количество текущих и новых Device Instance должно совпадать.");
  }
  const mapping=current_device_instances.map((oldId,index)=>String(oldId)+" → "+String(new_device_instances[index])).join("\n");
  if(!window.confirm(
    "Изменить BACnet Device Instance на удалённых устройствах?\n\n"+mapping
      +"\n\nОперация выполняет глобальный Who-Is, WriteProperty Object_Identifier и удалённый readback. "
      +"Устройства должны поддерживать изменение Object_Identifier."
  )) return;
  const response=await postJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/drivers/"+encodeURIComponent(driverId)+"/device-manager/change-device-ids",
    {current_device_instances,new_device_instances}
  );
  if(state.projectId!==projectId) return;
  if(response.station_configuration_committed!==true) {
    const failure=String(response.change?.failure_code||"unknown");
    const changed=Array.isArray(response.change?.changed)?response.change.changed:[];
    const confirmed=changed.map(item=>
      String(item.old_device_instance)+" → "+String(item.new_device_instance)
    ).join("; ");
    const failedIndex=Number.isInteger(response.change?.failed_index)
      ?String(response.change.failed_index+1):"не определён";
    note.textContent="Пакет Change Device ID не зафиксирован в Station. "
      +(confirmed
        ?"Удалённые устройства с подтверждённым readback: "+confirmed+". "
        :"Подтверждённый readback для завершённых элементов отсутствует. ")
      +"Возможное частичное изменение удалённой сети требует сверки через Discovery; "
      +"не повторяйте пакет до проверки. Ошибка на элементе №"+failedIndex+": "+failure+".";
    setStatus("BACnet Change Device ID: частичный результат; требуется reconciliation.");
    return;
  }
  await openProject(projectId);
  if(response.all_writes_acknowledged!==true || response.all_readbacks_verified!==true) {
    throw new Error("API не подтвердил полный ACK и readback для всего пакета; Station Tree не должен показывать операцию как завершённую.");
  }
  note.textContent="Change Device ID завершён: все удалённые WriteProperty подтверждены, Object_Identifier прочитан обратно и Station Tree, ProxyExt и BACnet resource references сохранены одной транзакцией.";
  setStatus("BACnet Change Device ID committed · "+mapping.replace(/\n/g,"; "),true);
}
function addBacnetChangeDeviceIdForm(node,host,note) {
  const title=document.createElement("h4");
  title.textContent="Change Device ID · Niagara Device Manager";
  host.append(title);
  const form=document.createElement("form");
  form.className="manager-command-form";
  const makeField=(labelText,placeholder)=>{
    const label=document.createElement("label");
    label.className="manager-command-field";
    const caption=document.createElement("span");
    caption.textContent=labelText;
    const input=document.createElement("input");
    input.type="text";
    input.placeholder=placeholder;
    input.autocomplete="off";
    label.append(caption,input);
    form.append(label);
    return input;
  };
  const current=makeField("Current Device Instance(s)","Например 1001,1002");
  const targets=makeField("New Device Instance(s)","Например 2001,2002");
  const submit=document.createElement("button");
  submit.type="submit";
  submit.className="discovery-action";
  submit.textContent="Change Device ID";
  form.append(submit);
  const hint=document.createElement("p");
  hint.className="notice";
  hint.textContent="Требуется роль с bacnet.change_device_id. Все цели проверяются до записи; для каждого устройства обязателен ACK и readback.";
  host.append(form,hint);
  form.addEventListener("submit",async event=>{
    event.preventDefault();
    submit.disabled=true;
    submit.textContent="Changing Device ID…";
    try {
      await changeBacnetDeviceIdsFromManager(node,current.value,targets.value,note);
    } catch(error) {
      if(!isAbortError(error)) {
        note.textContent="Change Device ID не выполнен: "+error.message;
        setStatus("BACnet Change Device ID: "+error.message);
      }
    } finally {
      submit.disabled=false;
      submit.textContent="Change Device ID";
    }
  });
}

async function discoverBacnetFromManager(node) {
  const networkNodeId=node.parent_id||"";
  const match=networkNodeId.match(/^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/);
  if(!match || !node.node_id.endsWith("/manager/bacnet-device-manager")) {
    throw new Error("Не удалось определить BACnetNetwork для Device Manager.");
  }
  const projectId=state.projectId;
  const [,appId,stationId,networkId,driverId]=match;
  const detailUrl="/api/v1/projects/"+encodeURIComponent(projectId)
    +"/applications/"+encodeURIComponent(appId)
    +"/stations/"+encodeURIComponent(stationId)
    +"/networks/"+encodeURIComponent(networkId)
    +"/drivers/"+encodeURIComponent(driverId);
  const detail=await getJson(detailUrl);
  if(detail.manifest?.protocol!=="bacnet" || detail.driver?.transport?.kind!=="ip") {
    throw new Error("Device Manager разрешён только для канонического BACnet/IP Driver.");
  }
  const transactionId=globalThis.crypto?.randomUUID ? globalThis.crypto.randomUUID()
    :("discovery-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2));
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)+"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)+"/drivers/"+encodeURIComponent(driverId)+"/discovery/inbox",
    {transaction_id:transactionId,probe:{low_device_instance:0,high_device_instance:4194302,timeout_ms:10000,max_devices:128}}
  );
  if(state.projectId!==projectId) return;
  if(result.accepted>0) {
    for(const observationId of result.observation_ids||[]) {
      state.discoveryContexts.set(observationId,{
        projectId,appId,stationId,networkId,driverId,generation:result.generation,
        applicationRevision:result.application_revision,documentRevision:result.document_revision,
        stationRevision:result.station_revision
      });
    }
    await openProject(projectId);
    await revealDiscoveryInbox(projectId,appId,stationId);
    setStatus("BACnet Discovery завершён · найдено: "+String(result.accepted),true);
  } else setStatus("BACnet Discovery завершён · устройства не обнаружены",true);
}

async function resolveBacnetDeviceContext(managerNode) {
  const deviceNode=state.nodes.get(managerNode.parent_id||"");
  if(!deviceNode || deviceNode.kind!=="device" || !deviceNode.protocol_address) {
    throw new Error("У Device отсутствует канонический BACnet protocol_address.");
  }
  const deviceMatch=deviceNode.protocol_address.match(/^(?:device:|.*\/device-instance\/)(\d+)$/);
  const driverMatch=(deviceNode.parent_id||"").match(
    /^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)\/devices$/
  );
  if(!deviceMatch || !driverMatch) {
    throw new Error("Не удалось определить BACnet Device Instance и Driver из Station-дерева.");
  }
  const [,appId,stationId,networkId,driverId]=driverMatch;
  const detail=await getJson(
    "/api/v1/projects/"+encodeURIComponent(state.projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/networks/"+encodeURIComponent(networkId)
      +"/drivers/"+encodeURIComponent(driverId)
  );
  if(detail.manifest?.protocol!=="bacnet" || detail.driver?.transport?.kind!=="ip") {
    throw new Error("Point Manager разрешён только для канонического BACnet/IP Driver.");
  }
  return {
    projectId:state.projectId, appId, stationId, networkId, driverId,
    deviceInstance:Number(deviceMatch[1]), deviceNodeId:deviceNode.node_id,
    deviceId:deviceNode.node_id.split("/").pop()
  };
}
async function withBacnetCommandLease(context,point,priority,activeLease,writeOperation) {
  const base="/api/v1/projects/"+encodeURIComponent(context.projectId)
    +"/applications/"+encodeURIComponent(context.appId)
    +"/stations/"+encodeURIComponent(context.stationId)
    +"/drivers/"+encodeURIComponent(context.driverId)+"/points/leases";
  if(typeof activeLease?.lease_id!=="string"||!activeLease.lease_id) {
    throw new Error("An active Station-owned BACnet lease is required before WriteProperty");
  }
  if(Number(activeLease.priority)!==Number(priority)) {
    throw new Error("BACnet lease priority changed; renew or reacquire control before writing");
  }
  // Reuse the lease already shown in Point Manager. A second grant for the
  // same point could create competing command ownership during WriteProperty.
  let renewed;
  try {
    renewed=await postJson(base+"/renew",{
      lease_id:activeLease.lease_id,
      point_id:point.point_id,
      duration_ms:60000
    });
  } catch(error) {
    // Drop stale or foreign browser recovery state; never retry a write with it.
    forgetBacnetCommandLease(context.appId+"::"+context.stationId+"::"+point.point_id);
    throw error;
  }
  const leaseId=renewed.lease_id||activeLease.lease_id;
  if(leaseId!==activeLease.lease_id) {
    throw new Error("Station changed the BACnet lease identity during renewal");
  }
  const leaseKey=context.appId+"::"+context.stationId+"::"+point.point_id;
  state.bacnetCommandLeases.set(leaseKey,{
    ...activeLease,lease_id:leaseId,priority,
    expires_at_ns:renewed.expires_at_ns??activeLease.expires_at_ns
  });
  persistBacnetCommandLeases();
  return writeOperation();
}
function bacnetResultValue(record) {
  if(!record) return "—";
  if(record.status!=="success") return "— ("+String(record.status||"error")+")";
  const value=record.typed_value?.value ?? record.value ?? record.read_succeeded;
  if(value===null || value===undefined) return JSON.stringify(record.typed_value??"");
  return typeof value==="string" ? value : JSON.stringify(value);
}
async function discoverBacnetPointFromManager(managerNode,context,object) {
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/points/discover",
    {
      device_instance:context.deviceInstance,
      object_type:object.object_type,
      object_instance:object.object_instance
    }
  );
  if(state.projectId!==context.projectId) return;
  state.bacnetPointDiscoverResults.set(bacnetLearnBranchKey(managerNode,object),{context,object,result});
  /* Niagara doDiscover() obtains one BFacets set and attaches it to every
   * BDiscoveryPoint whose PropertyInfo.facetControl is not "no". */
  let facetsError=null;
  try {
    await runBacnetPointManagerAction(managerNode,context,object,"facets");
  } catch(error) {
    if(isAbortError(error)) throw error;
    facetsError=error;
  }
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
  const propertyCount=String(result.worker?.result?.properties?.length||0);
  if(facetsError) {
    setStatus("BACnet Point Discover: свойства получены ("+propertyCount
      +"), Facets не получены: "+facetsError.message);
  } else {
    setStatus("BACnet Point Discover завершён · свойств: "+propertyCount,true);
  }
}
async function runBacnetPointManagerAction(managerNode,context,object,action) {
  const endpoint=action==="facets" ? "facets" : "priority-array/check";
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/points/"+endpoint,
    {
      device_instance:context.deviceInstance,
      object_type:object.object_type,
      object_instance:object.object_instance
    }
  );
  if(state.projectId!==context.projectId) return;
  const key=bacnetLearnBranchKey(managerNode,object);
  const record={context,object,result};
  if(action==="facets") state.bacnetPointFacetResults.set(key,record);
  else state.bacnetPriorityArrayResults.set(key,record);
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
  if(action==="facets") {
    setStatus("BACnet Facets завершён · свойств: "+String(result.worker?.result?.facets?.length||0),true);
  } else {
    const probe=result.worker?.result||{};
    const state=probe.state==="present"&&probe.supported===true
      ?"поддерживается":probe.state==="absent"&&probe.supported===false
        ?"явно отсутствует":"не подтверждён — запись закрыта";
    setStatus("BACnet Priority Array: "+state,true);
  }
}
async function expandBacnetPointArray(managerNode,context,object,propertyId) {
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/points/array-elements",
    {
      device_instance:context.deviceInstance,
      object_type:object.object_type,
      object_instance:object.object_instance,
      property_id:propertyId
    }
  );
  if(state.projectId!==context.projectId) return;
  state.bacnetPointArrayElementResults.set(bacnetLearnArrayKey(managerNode,object,propertyId),{
    context,object,propertyId,result
  });
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
  const elements=result.worker?.result?.elements||[];
  setStatus("BACnet ARRAY → ELEMENT завершён · элементов: "+String(elements.length),true);
}
async function learnBacnetPointsFromManager(managerNode) {
  const context=await resolveBacnetDeviceContext(managerNode);
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/points/learn",
    {device_instance:context.deviceInstance}
  );
  if(state.projectId!==context.projectId) return;
  state.bacnetPointLearnResults.set(managerNode.node_id,{context,result});
  clearBacnetLearnBranches(managerNode);
  let runtimeAvailable=false;
  try {
    const snapshot=await getJson(
      "/api/v1/projects/"+encodeURIComponent(context.projectId)
        +"/applications/"+encodeURIComponent(context.appId)
        +"/stations/"+encodeURIComponent(context.stationId)+"/runtime/points"
    );
    if(state.projectId===context.projectId) {
      state.runtimeByStation.set(context.appId+"::"+context.stationId,snapshot);
      runtimeAvailable=true;
    }
  } catch(error) {
    /* Learn is an engineering read and must remain usable while Station Runtime
     * is stopped or its snapshot endpoint is unavailable. The manager table
     * will show an explicit no-sample state rather than fabricating values. */
    if(isAbortError(error)) throw error;
  }
  if(state.selected?.node_id===managerNode.node_id) {
    renderNodeDetails(managerNode);
    startRuntimeAutoRefresh();
  }
  const payload=result.worker?.result;
  setStatus("BACnet Point Manager Learn завершён · объектов: "
    +String(payload?.objects?.length||0)
    +(runtimeAvailable?" · Runtime snapshot обновлён":" · Runtime snapshot недоступен"),true);
}
async function importSelectedBacnetPointsFromManager(managerNode,entry,rows,notice,submit) {
  const context=entry.context;
  if(!Array.isArray(rows)||rows.length===0) throw new Error("Выберите хотя бы одну точку.");
  const makeId=()=>globalThis.crypto?.randomUUID
    ? "point-"+globalThis.crypto.randomUUID()
    : "point-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2);
  const transactionId=globalThis.crypto?.randomUUID
    ? globalThis.crypto.randomUUID()
    : "bacnet-import-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2);
  const points=rows.map(row=>{
    const scalar=row.scalarSelect.value;
    const name=row.nameInput.value.trim();
    const unitCode=row.unitInput.value.trim();
    const dimension=row.dimensionSelect.value;
    if(!scalar||!name||!unitCode||!dimension) {
      throw new Error("Для каждой выбранной точки задайте имя, Niagara type, размерность и единицу.");
    }
    return {
      id:makeId(),name,
      object_type:row.object.object_type,
      object_instance:row.object.object_instance,
      property_id:row.propertyId,
      array_index:row.arrayIndex,
      niagara_type:row.typeSelect.value,
      scalar,dimension,unit_code:unitCode
    };
  });
  submit.disabled=true;
  notice.textContent="Проверка выбранных свойств и пакетная запись точек в Station…";
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/points/import",
    {transaction_id:transactionId,device_instance:context.deviceInstance,points}
  );
  if(result.accepted!==true) throw new Error("Station Store не подтвердил пакетный импорт BACnet Points.");
  notice.textContent="В Station сохранено точек: "+String(result.point_ids?.length||points.length)+". Обновляю Station Tree…";
  state.bacnetPointLearnResults.delete(managerNode.node_id);
  clearBacnetLearnBranches(managerNode);
  await openProject(context.projectId);
  setStatus("BACnet Point Manager · пакетно добавлено в Station: "+String(result.point_ids?.length||points.length),true);
}
export function bacnetLearnImportableProperties(resultRows) {
  return (Array.isArray(resultRows)?resultRows:[]).filter(row=>
    Number.isInteger(row?.property_id)&&!!row?.property_metadata);
}
export function bacnetLearnPropertyFacetRows(propertyMetadata,facetRows) {
  const control=String(propertyMetadata?.facet_control||"no");
  if(control==="no") return [];
  const available=(Array.isArray(facetRows)?facetRows:[])
    .filter(item=>Number(item?.property_id)!==87);
  if(control==="units") return available.filter(item=>Number(item?.property_id)===117);
  // Niagara PointLearn applies all device facets for "all", "enum" and
  // other non-"no" controls, except priPV which is a manager-only facet.
  return available;
}

export function bacnetLearnArrayIndices(elements) {
  /* BACnet array index 0 is the array-length read, not an element address.
   * PointLearn may import only concrete elements (1..N), never the length.
   * A device may repeat an element in a paged/merged response; expose each
   * concrete index once, in wire order, so one array slot cannot be imported
   * twice under the same ProxyExt address. */
  return [...new Set((Array.isArray(elements)?elements:[])
    .map(item=>item?.array_index)
    .filter(index=>Number.isSafeInteger(index)&&index>0&&index<=0xffffffff))]
    .sort((left,right)=>left-right);
}
const BACNET_OBJECT_TYPE_TAGS=[
  "analogInput","analogOutput","analogValue","binaryInput","binaryOutput","binaryValue",
  "calendar","command","device","eventEnrollment","file","group","loop","multiStateInput",
  "multiStateOutput","notificationClass","program","schedule","averaging","multiStateValue",
  "trendLog","lifeSafetyPoint","lifeSafetyZone","accumulator","pulseConverter","eventLog",
  "globalGroup","trendLogMultiple","loadControl","structuredView","accessDoor","unassigned31",
  "accessCredential","accessPoint","accessRights","accessUser","accessZone","credentialDataInput",
  "networkSecurity","bitstringValue","characterStringValue","datePatternValue","dateValue",
  "dateTimePatternValue","dateTimeValue","integerValue","largeAnalogValue","octetStringValue",
  "positiveIntegerValue","timePatternValue","timeValue","notificationForwarder",
  "alertEnrollment","channel","lightingOutput"
];
export function bacnetLearnSlotPathEscape(value) {
  const input=String(value??"");
  let escaped="";
  for(let index=0;index<input.length;index++) {
    const code=input.charCodeAt(index);
    const letter=(code>=65&&code<=90)||(code>=97&&code<=122);
    const valid=index===0?letter:(letter||(code>=48&&code<=57)||code===95);
    if(valid) { escaped+=input[index]; continue; }
    const hex=code.toString(16);
    if(code<16) escaped+="$0"+hex;
    else if(code<256) escaped+="$"+hex.padStart(2,"0");
    else if(code<4096) escaped+="$u0"+hex.padStart(3,"0");
    else escaped+="$u"+hex.padStart(4,"0");
  }
  return escaped;
}
export function bacnetLearnDefaultPointName(object,propertyId,propertyName,arrayIndex,objectName="") {
  const objectType=Number(object?.object_type);
  const objectTag=BACNET_OBJECT_TYPE_TAGS[objectType]||String(objectType);
  let name=String(objectName||objectTag+":"+String(object?.object_instance??""));
  if(Number(propertyId)!==85) name+="-"+String(propertyName||propertyId);
  if(arrayIndex!==null&&arrayIndex!==undefined) name+="_"+String(arrayIndex);
  return bacnetLearnSlotPathEscape(name.replaceAll("/","."));
}
function bacnetLearnBranchKey(managerNode,object) {
  return managerNode.node_id+"::"+String(object.object_type)+":"+String(object.object_instance);
}
function bacnetLearnArrayKey(managerNode,object,propertyId) {
  return bacnetLearnBranchKey(managerNode,object)+"::property:"+String(propertyId);
}
function clearBacnetLearnBranches(managerNode) {
  const prefix=managerNode.node_id+"::";
  for(const map of [state.bacnetPointDiscoverResults,state.bacnetPointFacetResults,
    state.bacnetPointArrayElementResults,state.bacnetPriorityArrayResults]) {
    for(const key of map.keys()) if(String(key).startsWith(prefix)) map.delete(key);
  }
}
function addBacnetPointImportForm(managerNode,host,entry,detail,resultRows,branchKey) {
  const discoverableProperties=bacnetLearnImportableProperties(resultRows);
  if(discoverableProperties.length===0) return;
  const title=document.createElement("h3");
  title.className="section-title";
  title.textContent="Point Manager · Add selected points";
  host.append(title);
  const note=document.createElement("p");
  note.className="notice";
  note.textContent="Выберите строки и Niagara Point type. Read/Write доступ выдаётся только для commandable Present_Value после успешной проверки Priority_Array. Команда проходит Station Runtime reservation, Worker fencing, BACnet ACK и обязательный удалённый readback; остальные точки остаются read-only.";
  host.append(note);

  const makeField=(label,control)=>{
    const wrap=document.createElement("label");
    wrap.textContent=label;
    wrap.append(control);
    return wrap;
  };
  const existingPoints=entry.result.worker?.result?.existing_points||[];
  addBacnetExistingPointManagerTable(managerNode,host,entry);
  const learnPayload=entry.result.worker?.result||{};
  const objectNameRow=(learnPayload.object_names||[]).find(item=>
    item.object?.object_type===detail.object.object_type
    && item.object?.object_instance===detail.object.object_instance
    && item.property_id===77);
  const objectName=objectNameRow?.status==="success"
    ?bacnetResultValue(objectNameRow).trim():"";
  const candidates=[];
  for(const property of discoverableProperties) {
    const metadata=property.property_metadata||{};
    const arrayIndexOptions=metadata.is_array===true
      ?(()=>{const arrayResult=state.bacnetPointArrayElementResults.get(
          bacnetLearnArrayKey(managerNode,detail.object,property.property_id));
        return arrayResult?bacnetLearnArrayIndices(arrayResult.result.worker?.result?.elements||[]):[];})()
      :[null];
    for(const arrayIndex of arrayIndexOptions) {
      const proposed=bacnetLearnTypeCandidates(detail.object.object_type,metadata,arrayIndex)
        .filter(item=>item.type.endsWith("Point"));
      if(proposed.length===0) continue;
      const duplicate=bacnetLearnExistingPoint(existingPoints,detail.object,property.property_id,arrayIndex);
      const propertyName=String(metadata.name||property.property_id);
      const defaultName=bacnetLearnDefaultPointName(
        detail.object,property.property_id,propertyName,arrayIndex,objectName
      );
      candidates.push({property,arrayIndex,proposed,duplicate,defaultName,metadata});
    }
  }
  if(candidates.length===0) {
    const empty=document.createElement("p");
    empty.className="notice";
    empty.textContent="Нет доступных кандидатов Niagara PointLearn. Для ARRAY сначала выполните Expand и получите список элементов.";
    host.append(empty);
    return;
  }
  const toolbar=document.createElement("div");
  toolbar.className="manager-selection-toolbar";
  const selectAll=document.createElement("button");
  selectAll.type="button";selectAll.className="secondary-button";
  selectAll.textContent="Select available";
  const clearAll=document.createElement("button");
  clearAll.type="button";clearAll.className="secondary-button";
  clearAll.textContent="Clear selection";
  const count=document.createElement("span");
  count.className="notice";
  const table=document.createElement("table");
  table.className="driver-detail-table";
  const thead=document.createElement("thead"),head=document.createElement("tr");
  for(const label of ["Add","Station Point Name","Property / Index","Niagara Point type","Scalar","Dimension","Unit","Match"]) {
    const th=document.createElement("th");th.textContent=label;head.append(th);
  }
  thead.append(head);table.append(thead);
  const body=document.createElement("tbody");
  const rowControls=[];
  const updateCount=()=>{
    const selected=rowControls.filter(row=>row.checkbox.checked&&!row.checkbox.disabled).length;
    count.textContent="Selected: "+String(selected)+" / "+String(rowControls.filter(row=>!row.checkbox.disabled).length);
  };
  for(const candidate of candidates) {
    const tr=document.createElement("tr");
    const checkbox=document.createElement("input");
    checkbox.type="checkbox";
    checkbox.disabled=!!candidate.duplicate;
    checkbox.addEventListener("change",updateCount);
    const typeSelect=document.createElement("select");
    for(const proposed of candidate.proposed) {
      const option=document.createElement("option");
      option.value=proposed.type;
      option.textContent=proposed.label;
      option.dataset.scalarHint=proposed.scalarHint||"";
      typeSelect.append(option);
    }
    const scalarSelect=document.createElement("select");
    const scalarOptions=[
      ["bool","Boolean"],["i32","Int32"],["i64","Int64"],["u32","UInt32"],
      ["u64","UInt64"],["f32","Float32"],["f64","Float64"],["string","String"]
    ];
    for(const [value,label] of scalarOptions) {
      const option=document.createElement("option");option.value=value;option.textContent=label;scalarSelect.append(option);
    }
    const scalarForType=type=>{
      if(type.startsWith("BBoolean")) return "bool";
      if(type.startsWith("BEnum")) return "i32";
      if(type.startsWith("BString")) return "string";
      if(type.startsWith("BNumeric")) return "f64";
      return "f64";
    };
    scalarSelect.value=typeSelect.selectedOptions[0]?.dataset.scalarHint||scalarForType(typeSelect.value);
    scalarSelect.disabled=true;
    scalarSelect.title="Scalar derives from the selected Niagara Point type";
    typeSelect.addEventListener("change",()=>{
      scalarSelect.value=typeSelect.selectedOptions[0]?.dataset.scalarHint||scalarForType(typeSelect.value);
    });
    const nameInput=document.createElement("input");
    nameInput.type="text";nameInput.maxLength=256;nameInput.value=candidate.defaultName;
    const dimensionSelect=document.createElement("select");
    for(const [value,label] of [["dimensionless","Dimensionless"],["temperature","Temperature"],
      ["pressure","Pressure"],["flow","Flow"],["length","Length"],["time","Time"],
      ["electrical","Electrical"],["energy","Energy"],["humidity","Humidity"],["other","Other"]]) {
      const option=document.createElement("option");option.value=value;option.textContent=label;dimensionSelect.append(option);
    }
    const unitInput=document.createElement("input");
    unitInput.type="text";unitInput.maxLength=64;unitInput.value="1";
    const cells=[
      checkbox,
      nameInput,
      document.createTextNode(String(candidate.metadata.name||candidate.property.property_id)
        +(candidate.arrayIndex===null?"":" ["+String(candidate.arrayIndex)+"]")),
      typeSelect,scalarSelect,dimensionSelect,unitInput,
      document.createTextNode(candidate.duplicate
        ?"Existing: "+String(candidate.duplicate.name||candidate.duplicate.point_id)
        :"New")
    ];
    for(const control of cells) {
      const td=document.createElement("td");
      if(control instanceof Node) td.append(control); else td.append(control);
      tr.append(td);
    }
    if(candidate.duplicate) tr.classList.add("manager-existing-row");
    body.append(tr);
    rowControls.push({
      checkbox,typeSelect,scalarSelect,nameInput,dimensionSelect,unitInput,
      object:detail.object,propertyId:candidate.property.property_id,arrayIndex:candidate.arrayIndex
    });
  }
  table.append(body);
  selectAll.addEventListener("click",()=>{
    for(const row of rowControls) if(!row.checkbox.disabled) row.checkbox.checked=true;
    updateCount();
  });
  clearAll.addEventListener("click",()=>{
    for(const row of rowControls) row.checkbox.checked=false;
    updateCount();
  });
  toolbar.append(selectAll,clearAll,count);
  host.append(toolbar,table);
  const submit=document.createElement("button");
  submit.type="button";submit.className="discovery-action";
  submit.textContent="Add selected points to Station";
  submit.addEventListener("click",async()=>{
    const selected=rowControls.filter(row=>row.checkbox.checked&&!row.checkbox.disabled);
    if(selected.length===0) {note.textContent="Нет выбранных точек.";return;}
    submit.disabled=true;submit.textContent="Adding…";
    try {await importSelectedBacnetPointsFromManager(managerNode,entry,selected,note,submit);}
    catch(error) {
      if(!isAbortError(error)) {
        note.textContent="BACnet Point Import failed: "+error.message;
        setStatus("BACnet Import: "+error.message);
      }
    } finally {submit.disabled=false;submit.textContent="Add selected points to Station";}
  });
  host.append(submit);
  updateCount();
}
export function bacnetLearnPrimaryValuePropertyId(objectType) {
  switch(Number(objectType)) {
    case 8: return 112;
    case 9: return 36;
    case 10: return 42;
    case 15: return 17;
    case 16: return 92;
    case 18: return 125;
    case 20: case 25: case 27: return 141;
    case 29: return 208;
    default: return 85;
  }
}
export function bacnetLearnTypeCandidates(objectType,propertyMetadata,arrayIndex=null) {
  const objectTypeId=Number(objectType);
  const asnType=Number(propertyMetadata?.asn_type);
  const propertyType=String(propertyMetadata?.niagara_type||propertyMetadata?.type||"");
  const writableFirst=[1,4,14].includes(objectTypeId);
  const candidates=[];
  const add=(kind,writable)=>{
    const suffix=writable?"Writable":"Point";
    const names={
      numeric:{type:"BNumeric"+suffix,label:"Numeric "+(writable?"Writable":"Point"),scalarHint:
        ({2:"u32",3:"i32",4:"f32",5:"f64"})[asnType]||null},
      boolean:{type:"BBoolean"+suffix,label:"Boolean "+(writable?"Writable":"Point"),scalarHint:"bool"},
      enum:{type:"BEnum"+suffix,label:"Enum "+(writable?"Writable":"Point"),scalarHint:"i32"},
      string:{type:"BString"+suffix,label:"String "+(writable?"Writable":"Point"),scalarHint:"string"}
    };
    candidates.push(names[kind]);
  };
  const pair=(kind,writableOrder)=>{
    if(writableOrder){add(kind,true);add(kind,false);}
    else {add(kind,false);add(kind,true);}
  };
  const numeric=order=>pair("numeric",order);
  const boolean=order=>pair("boolean",order);
  const enumeration=order=>pair("enum",order);
  if(asnType===0 || asnType===-1 || asnType===-3) return [];
  if(asnType===-2) {
    if(!Number.isInteger(arrayIndex)||arrayIndex<=0) return [];
    if(objectTypeId===1||objectTypeId===2) {
      numeric(true);boolean(true);enumeration(true);
    } else if(objectTypeId===4||objectTypeId===5) {
      boolean(true);enumeration(true);numeric(true);
    } else if(objectTypeId===14||objectTypeId===19) {
      enumeration(true);numeric(true);boolean(true);
    } else {
      numeric(false);boolean(false);enumeration(false);
    }
    pair("string",false);
    return candidates;
  }
  switch(asnType) {
    case 1: boolean(writableFirst); break;
    case 2:
    case 3: enumeration(writableFirst);boolean(writableFirst);break;
    case 4:
    case 5: numeric(writableFirst);break;
    case 9:
      if(propertyType==="bacnet:BacnetBinaryPv") boolean(writableFirst);
      enumeration(writableFirst);
      break;
    default: break;
  }
  pair("string",false);
  return candidates;
}
export function bacnetLearnExistingPoint(existingPoints,object,propertyId,arrayIndex=null) {
  return (Array.isArray(existingPoints)?existingPoints:[]).find(point=>
    Number(point.object_type)===Number(object?.object_type)
    && Number(point.object_instance)===Number(object?.object_instance)
    && Number(point.property_id)===Number(propertyId)
    && (point.array_index??null)===(arrayIndex??null)
  )||null;
}
function addBacnetExistingPointManagerTable(managerNode,host,entry) {
  const points=entry.result.worker?.result?.existing_points||[];
  const title=document.createElement("h3");title.className="section-title";
  title.textContent="Niagara Point Manager · Station points";host.append(title);
  const note=document.createElement("p");note.className="notice";
  note.textContent="18-полевая проекция Point Manager. Не реализованные в канонической Station-модели поля отмечены как Not modeled; Read Value берётся только из подтверждённого Runtime snapshot, а не из Learn-кэша.";
  host.append(note);
  const visibility=new Map(BACNET_POINT_MANAGER_COLUMNS.map(column=>[column.id,column.visible]));
  const chooser=document.createElement("div");chooser.className="manager-selection-toolbar";
  const chooserLabel=document.createElement("span");chooserLabel.textContent="Columns:";
  chooser.append(chooserLabel);
  const wrap=document.createElement("div");wrap.className="bacnet-point-manager-grid";
  const table=document.createElement("table");table.className="driver-detail-table";
  const thead=document.createElement("thead"),head=document.createElement("tr");
  const iconHead=document.createElement("th");iconHead.textContent="";head.append(iconHead);
  for(const column of BACNET_POINT_MANAGER_COLUMNS) {
    const th=document.createElement("th");th.textContent=column.label;th.hidden=!column.visible;
    th.dataset.column=column.id;head.append(th);
    const label=document.createElement("label");label.className="manager-column-toggle";
    const checkbox=document.createElement("input");checkbox.type="checkbox";
    checkbox.checked=column.visible;checkbox.addEventListener("change",()=>{
      visibility.set(column.id,checkbox.checked);
      table.querySelectorAll('[data-column="'+column.id+'"]').forEach(cell=>{cell.hidden=!checkbox.checked;});
    });
    label.append(checkbox,document.createTextNode(column.label));chooser.append(label);
  }
  thead.append(head);table.append(thead);
  const body=document.createElement("tbody");
  const runtimeKey=entry.context.appId+"::"+entry.context.stationId;
  const runtime=state.runtimeByStation.get(runtimeKey);
  const runtimeValue=point=>{
    const sample=runtime?.points?.find(item=>item.point_id===point.point_id)?.value;
    if(sample && typeof sample==="object"
        && Object.prototype.hasOwnProperty.call(sample,"value")) {
      return sample.value;
    }
    return sample??null;
  };
  if(points.length===0) {
    const row=document.createElement("tr"),cell=document.createElement("td");
    cell.colSpan=19;cell.textContent="Для этого BACnet Device в Station пока нет импортированных точек.";
    row.append(cell);body.append(row);
  }
  for(const point of points) {
    const sample=runtime?.points?.find(item=>item.point_id===point.point_id)?.value;
    const pointIdentity=bacnetPointManagerObjectIdentity(point);
    const priorityRecord=pointIdentity
      ?state.bacnetPriorityArrayResults.get(bacnetLearnBranchKey(managerNode,pointIdentity))
      :null;
    const projectedPoint=bacnetPointManagerWithPriorityArrayProbe(
      point,priorityRecord?.result?.worker?.result
    );
    const cells=bacnetPointManagerRow(projectedPoint,sample);
    const row=document.createElement("tr");
    row.dataset.runtimePointId=point.point_id;
    const icon=document.createElement("td");icon.textContent="●";icon.title="BACnet Station point";row.append(icon);
    for(const column of BACNET_POINT_MANAGER_COLUMNS) {
      const cell=document.createElement("td");cell.dataset.column=column.id;
      cell.textContent=String(cells[column.id]??"—");cell.hidden=!visibility.get(column.id);
      if(column.id==="write_status" && bacnetPointManagerCanWrite(cells)) {
        const context=entry.context;
        const leaseKey=context.appId+"::"+context.stationId+"::"+point.point_id;
        const leasePath="/api/v1/projects/"+encodeURIComponent(context.projectId)
          +"/applications/"+encodeURIComponent(context.appId)
          +"/stations/"+encodeURIComponent(context.stationId)
          +"/drivers/"+encodeURIComponent(context.driverId)+"/points/leases";
        const leaseState=state.bacnetCommandLeases.get(leaseKey);
        const leaseButton=document.createElement("button");leaseButton.type="button";
        leaseButton.className="secondary-button";
        leaseButton.textContent=leaseState?"Продлить lease":"Взять управление";
        leaseButton.title="Station-owned command lease · RBAC + audit + generation/fencing";
        leaseButton.addEventListener("click",async event=>{
          event.stopPropagation();
          let priority=leaseState?.priority;
          if(!leaseState) {
            const priorityText=window.prompt("BACnet priority для управления (1..16)","16");
            if(priorityText===null) return;
            if(!/^(?:[1-9]|1[0-6])$/.test(priorityText.trim())) {
              setStatus("BACnet priority must be an integer from 1 to 16.");return;
            }
            priority=Number(priorityText.trim());
          }
          leaseButton.disabled=true;
          try {
            const result=await postJson(leasePath+(leaseState?"/renew":""),leaseState
              ?{lease_id:leaseState.lease_id,point_id:point.point_id,duration_ms:60000}
              :{point_ids:[point.point_id],allowed_priorities:[priority],duration_ms:60000});
            const leaseId=result.lease_id||leaseState?.lease_id;
            if(!leaseId) throw new Error("Host did not return a Station lease id");
            state.bacnetCommandLeases.set(leaseKey,{lease_id:leaseId,priority,expires_at_ns:result.expires_at_ns});
            persistBacnetCommandLeases();
            setStatus(leaseState?"BACnet command lease продлён":"BACnet command lease получен · "+String(point.name||point.point_id),true);
            if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
          } catch(error) {
            if(leaseState) forgetBacnetCommandLease(leaseKey);
            setStatus("BACnet lease: "+error.message);
          } finally { leaseButton.disabled=false; }
        });
        cell.append(document.createTextNode(" "),leaseButton);
        if(leaseState) {
          const release=document.createElement("button");release.type="button";
          release.className="secondary-button";release.textContent="Освободить";
          release.addEventListener("click",async event=>{
            event.stopPropagation();release.disabled=true;
            try {
              await postJson(leasePath+"/revoke",{lease_id:leaseState.lease_id,point_id:point.point_id});
              forgetBacnetCommandLease(leaseKey);
              setStatus("BACnet command lease отозван · "+String(point.name||point.point_id),true);
              if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
            } catch(error) { setStatus("BACnet lease revoke: "+error.message); }
            finally { release.disabled=false; }
          });
          cell.append(document.createTextNode(" "),release);
        }
        const write=document.createElement("button");write.type="button";
        write.className="secondary-button";write.textContent="Write";
        write.title="BACnet WriteProperty · selectable priority 1..16 · ACK + remote readback";
        write.addEventListener("click",async event=>{
          event.stopPropagation();
          const scalar=String(point.point_scalar||"");
          const objectType=Number(point.object_type);
          const kind=[1,2].includes(objectType)&&(scalar==="f32"||scalar==="f64")?"real":
            [4,5].includes(objectType)&&scalar==="bool"?"boolean":
            [14,19].includes(objectType)&&(scalar==="i32"||scalar==="u32"||scalar==="u64")
              ?"enumerated":null;
          if(!kind) {
            setStatus("Write закрыт: тип точки не поддержан для BACnet Present_Value.");
            return;
          }
          const current=runtimeValue(point);
          const entered=window.prompt(
            "Write "+String(point.name||point.point_id)+" · BACnet Present_Value",
            current===null||current===undefined?"":String(current)
          );
          if(entered===null) return;
          const activeLease=state.bacnetCommandLeases.get(leaseKey);
          if(!activeLease) { setStatus("Сначала нажмите «Взять управление» и получите активный Station lease."); return; }
          const priority=activeLease.priority;
          let typed;
          if(kind==="boolean") {
            if(!["true","false"].includes(entered.trim().toLowerCase())) {
              setStatus("Для Binary Value введите true или false.");
              return;
            }
            typed={kind,value:entered.trim().toLowerCase()==="true"};
          } else if(kind==="real") {
            const numeric=Number(entered);
            if(!Number.isFinite(numeric)) { setStatus("Введите конечное числовое значение."); return; }
            typed={kind,value:numeric};

          } else {
            if(!/^[0-9]+$/.test(entered.trim())) { setStatus("Введите целое положительное значение."); return; }
            const numeric=Number(entered.trim());
            if(!Number.isSafeInteger(numeric)||numeric<=0) { setStatus("Для BACnet Multi-State Present_Value требуется целое значение от 1."); return; }
            typed={kind,value:numeric};
          }
          write.disabled=true;write.textContent="Writing…";
          try {
            const context=entry.context;
            const { baseline }=await captureBacnetRuntimeBaseline(context,point.point_id);
            const result=await withBacnetCommandLease(context,point,priority,activeLease,()=>postJson(
              "/api/v1/projects/"+encodeURIComponent(context.projectId)
                +"/applications/"+encodeURIComponent(context.appId)
                +"/stations/"+encodeURIComponent(context.stationId)
                +"/drivers/"+encodeURIComponent(context.driverId)+"/points/write",
              {
                point_id:point.point_id,
                device_instance:context.deviceInstance,
                object_type:point.object_type,
                object_instance:point.object_instance,
                priority,
                value:typed
              }
            ));
            const readback=result.result?.readback;
            const prioritySlot=result.result?.priority_slot;
            if(result.result?.acknowledged!==true||!readback||!prioritySlot) {
              throw new Error("BACnet WriteProperty did not return ACK and selected-slot readback");
            }
            const runtimeProof=await waitForBacnetRuntimeReadback(
              context,point.point_id,readback.value,baseline
            );
            if(runtimeProof.snapshot) applyBacnetRuntimeSnapshot(context,runtimeProof.snapshot);
            if(runtimeProof.confirmed) {
              setStatus("BACnet WriteProperty ACK · Priority_Array["+priority+"] verified = "+String(prioritySlot.value)
                +" · Present_Value = "+String(readback.value)+" · "+String(point.name||point.point_id)
                +" · Station Runtime sample confirmed",true);
            } else {
              setStatus("BACnet WriteProperty ACK + remote readback verified · Station Runtime has not published a newer matching sample yet. Do not retry the command; refresh Runtime.",true);
            }
            if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
          } catch(error) {
            setStatus("BACnet WriteProperty: "+error.message);
          } finally {
            write.disabled=false;write.textContent="Write";
          }
        });
        cell.append(document.createTextNode(" "),write);
        const relinquish=document.createElement("button");relinquish.type="button";
        relinquish.className="secondary-button";relinquish.textContent="Relinquish";
        relinquish.title="BACnet WriteProperty NULL · only the Station-owned lastWriteLevel can be relinquished";
        relinquish.addEventListener("click",async event=>{
          event.stopPropagation();
          const activeLease=state.bacnetCommandLeases.get(leaseKey);
          if(!activeLease) { setStatus("Для Relinquish сначала получите Station lease."); return; }
          const priority=activeLease.priority;
          relinquish.disabled=true;relinquish.textContent="Relinquishing…";
          try {
            const context=entry.context;
            const { baseline }=await captureBacnetRuntimeBaseline(context,point.point_id);
            const result=await withBacnetCommandLease(context,point,priority,activeLease,()=>postJson(
              "/api/v1/projects/"+encodeURIComponent(context.projectId)
                +"/applications/"+encodeURIComponent(context.appId)
                +"/stations/"+encodeURIComponent(context.stationId)
                +"/drivers/"+encodeURIComponent(context.driverId)+"/points/write",
              {
                point_id:point.point_id,
                device_instance:context.deviceInstance,
                object_type:point.object_type,
                object_instance:point.object_instance,
                priority,
                value:{kind:"null",value:null}
              }
            ));
            const readback=result.result?.readback;
            const prioritySlot=result.result?.priority_slot;
            if(result.result?.acknowledged!==true||!readback
                ||prioritySlot?.value_type!=="null"||prioritySlot?.value!==null) {
              throw new Error("BACnet relinquish did not return ACK and verified NULL slot readback");
            }
            const runtimeProof=await waitForBacnetRuntimeReadback(
              context,point.point_id,readback.value,baseline
            );
            // Use the same guarded publication path as WriteProperty:
            // a verified Station snapshot must refresh both cached runtime
            // state and the visible Point/Property Sheet, without allowing
            // an older generation or sequence to roll the tree back.
            if(runtimeProof.snapshot) applyBacnetRuntimeSnapshot(context,runtimeProof.snapshot);
            if(runtimeProof.confirmed) {
              setStatus("BACnet priority "+priority+" relinquished · Priority_Array slot verified NULL · "+String(point.name||point.point_id)
                +" · Present_Value = "+String(readback.value)+" · Station Runtime sample confirmed",true);
            } else {
              setStatus("BACnet relinquish ACK + remote readback verified · Station Runtime has not published a newer matching sample yet. Do not retry the command; refresh Runtime.",true);
            }
            if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
          } catch(error) {
            setStatus("BACnet Relinquish: "+error.message);
          } finally {
            relinquish.disabled=false;relinquish.textContent="Relinquish";
          }
        });
        cell.append(document.createTextNode(" "),relinquish);
      }
      if(column.id==="name") {
        const open=document.createElement("button");open.type="button";
        open.className="secondary-button";open.textContent="Open";open.title="Открыть эту точку в Station Tree";
        open.addEventListener("click",event=>{
          event.stopPropagation();
          const pointNode=Array.from(state.nodes.values()).find(node=>
            node.kind==="point" && node.node_id.endsWith("/"+point.point_id));
          const treeRow=pointNode
            ?Array.from(document.querySelectorAll(".tree-row")).find(item=>item.dataset.nodeId===pointNode.node_id)
            :null;
          if(pointNode&&treeRow) selectNode(pointNode,treeRow);
          else setStatus("Точка сохранена в Station, но её узел сейчас не загружен в дереве. Обновите Station Tree.");
        });
        const copy=document.createElement("button");copy.type="button";
        copy.className="secondary-button";copy.textContent="Copy ID";
        copy.addEventListener("click",event=>{event.stopPropagation();void copyText(point.point_id);});
        cell.append(document.createTextNode(" "),open,copy);
      }
      row.append(cell);
    }
    body.append(row);
  }
  table.append(body);wrap.append(table);host.append(chooser,wrap);
}
function addBacnetPointLearnTable(managerNode,host,entry) {
  const payload=entry.result.worker?.result;
  const objects=payload?.objects||[];
  const names=payload?.object_names||[];
  const properties=payload?.object_properties||[];
  const existingPoints=payload?.existing_points||[];
  const title=document.createElement("h3"); title.className="section-title";
  title.textContent="Niagara PointLearn · Device Objects"; host.append(title);
  const table=document.createElement("table"); table.className="driver-detail-table";
  const thead=document.createElement("thead"),head=document.createElement("tr");
  for(const label of ["Object Type","Instance","Object Name","Primary Value","Description","Existing Points","Learn"]) {
    const th=document.createElement("th"); th.textContent=label; head.append(th);
  }
  thead.append(head); table.append(thead);
  const tbody=document.createElement("tbody");
  if(objects.length===0) {
    const tr=document.createElement("tr"),td=document.createElement("td");
    td.colSpan=7; td.textContent="Device Object_List пуст — Niagara Learn не обнаружил объектов.";
    tr.append(td); tbody.append(tr);
  }
  for(const object of objects) {
    const objectType=object.object_type,objectInstance=object.object_instance;
    const branchKey=bacnetLearnBranchKey(managerNode,object);
    const matches=(rows,propertyId)=>rows.find(item=>
      item.object?.object_type===objectType
      && item.object?.object_instance===objectInstance
      && item.property_id===propertyId);
    const name=matches(names,77);
    const present=matches(properties,bacnetLearnPrimaryValuePropertyId(objectType));
    const description=matches(properties,28);
    const objectExisting=existingPoints.filter(point=>
      Number(point.object_type)===Number(objectType)
      && Number(point.object_instance)===Number(objectInstance));
    const row=document.createElement("tr");
    for(const value of [String(objectType),String(objectInstance),bacnetResultValue(name),
      bacnetResultValue(present),bacnetResultValue(description),
      objectExisting.map(point=>String(point.name||point.point_id)).join(", ")||"—"]) {
      const td=document.createElement("td"); td.textContent=value; row.append(td);
    }
    const action=document.createElement("td");
    const toggle=document.createElement("button"); toggle.type="button";
    toggle.className="secondary-button";
    const branchRow=document.createElement("tr");
    branchRow.className="bacnet-learn-object-branch";
    const branchCell=document.createElement("td"); branchCell.colSpan=7;
    const branch=document.createElement("div"); branch.className="bacnet-learn-branch";
    branchCell.append(branch); branchRow.append(branchCell);
    const detail=state.bacnetPointDiscoverResults.get(branchKey);
    branchRow.hidden=!detail;
    toggle.textContent=detail?"Collapse":"Expand properties";
    toggle.setAttribute("aria-expanded",detail?"true":"false");
    toggle.addEventListener("click",async()=>{
      if(!branchRow.hidden) {
        branchRow.hidden=true; toggle.textContent="Expand properties";
        toggle.setAttribute("aria-expanded","false"); return;
      }
      if(!state.bacnetPointDiscoverResults.has(branchKey)) {
        toggle.disabled=true; toggle.textContent="Discovering…";
        try { await discoverBacnetPointFromManager(managerNode,entry.context,object); }
        catch(error) {
          if(!isAbortError(error)) setStatus("BACnet Point Discover: "+error.message);
        } finally { toggle.disabled=false; }
        return;
      }
      branchRow.hidden=false; toggle.textContent="Collapse";
      toggle.setAttribute("aria-expanded","true");
    });
    action.append(toggle);
    for(const [label,actionKind] of [["Facets","facets"],["Priority Array","priority"]]) {
      const extra=document.createElement("button"); extra.type="button";
      extra.className="secondary-button"; extra.textContent=label;
      extra.addEventListener("click",async()=>{
        extra.disabled=true; extra.textContent=label+"…";
        try { await runBacnetPointManagerAction(managerNode,entry.context,object,actionKind); }
        catch(error) { if(!isAbortError(error)) setStatus("BACnet "+label+": "+error.message); }
        finally { extra.disabled=false; extra.textContent=label; }
      });
      action.append(extra);
    }
    row.append(action); tbody.append(row,branchRow);
    if(detail) {
      const resultRows=detail.result.worker?.result?.properties||[];
      const propertyTable=document.createElement("table");
      propertyTable.className="driver-detail-table bacnet-learn-property-tree";
      const propertyHead=document.createElement("tr");
      for(const label of ["","Object Name","Object ID","Property Identifier","Index","Value","Description"]) {
        const th=document.createElement("th"); th.textContent=label; propertyHead.append(th);
      }
      const propertyThead=document.createElement("thead"); propertyThead.append(propertyHead);
      propertyTable.append(propertyThead);
      const propertyBody=document.createElement("tbody");
      const facets=state.bacnetPointFacetResults.get(branchKey);
      const deviceFacets=facets?.result.worker?.result?.facets||[];
      const objectNameRow=names.find(item=>
        item.object?.object_type===objectType
        && item.object?.object_instance===objectInstance
        && item.property_id===77);
      const objectDescriptionRow=properties.find(item=>
        item.object?.object_type===objectType
        && item.object?.object_instance===objectInstance
        && item.property_id===28);
      const objectName=bacnetResultValue(objectNameRow);
      const objectDescription=bacnetResultValue(objectDescriptionRow);
      for(const property of resultRows) {
        const metadata=property.property_metadata||{};
        const propertyId=property.property_id;
        const propertyRow=document.createElement("tr");
        const iconCell=document.createElement("td"); iconCell.textContent="●";
        iconCell.title="BACnet discovered property"; propertyRow.append(iconCell);
        const values=[objectName,String(objectType)+":"+String(objectInstance),
          String(metadata.name||propertyId)];
        for(const value of values) {
          const td=document.createElement("td"); td.textContent=value; propertyRow.append(td);
        }
        const indexCell=document.createElement("td");
        const valueCell=document.createElement("td");
        valueCell.textContent=bacnetResultValue(property);
        const applicableFacets=bacnetLearnPropertyFacetRows(metadata,deviceFacets);
        valueCell.title="Read status: "+String(property.status||"—")
          +" · ASN: "+String(metadata.asn_type??"—")
          +" · Facets: "+(applicableFacets.length
            ?applicableFacets.map(item=>String(item.name||item.property_id)+": "
              +bacnetResultValue({status:item.status,typed_value:item.typed_value})).join("; ")
            :"—");
        const descriptionCell=document.createElement("td");
        descriptionCell.textContent=objectDescription;
        const arrayKey=bacnetLearnArrayKey(managerNode,object,propertyId);
        const arrayResult=state.bacnetPointArrayElementResults.get(arrayKey);
        if(metadata.is_array===true) {
          const expand=document.createElement("button"); expand.type="button";
          expand.className="secondary-button"; expand.textContent=arrayResult?"Collapse elements":"Expand elements";
          expand.setAttribute("aria-expanded",arrayResult?"true":"false");
          const elementRow=document.createElement("tr"); elementRow.hidden=!arrayResult;
          const elementCell=document.createElement("td"); elementCell.colSpan=7;
          if(arrayResult) {
            const elementsTable=document.createElement("table");
            elementsTable.className="driver-detail-table bacnet-learn-array-tree";
            const eh=document.createElement("tr");
            for(const label of ["Array Index","Typed Value","Read Status","Existing"]) {
              const th=document.createElement("th"); th.textContent=label; eh.append(th);
            }
            const eth=document.createElement("thead"); eth.append(eh); elementsTable.append(eth);
            const eb=document.createElement("tbody");
            for(const element of arrayResult.result.worker?.result?.elements||[]) {
              const er=document.createElement("tr");
              const duplicate=bacnetLearnExistingPoint(existingPoints,object,propertyId,element.array_index);
              for(const value of [String(element.array_index),bacnetResultValue({
                status:element.status,typed_value:element.typed_value
              }),String(element.status||"—"),
              duplicate?String(duplicate.name||duplicate.point_id):"—"]) {
                const cell=document.createElement("td"); cell.textContent=value; er.append(cell);
              }
              eb.append(er);
            }
            elementsTable.append(eb); elementCell.append(elementsTable);
          }
          elementRow.append(elementCell);
          expand.addEventListener("click",async()=>{
            if(state.bacnetPointArrayElementResults.has(arrayKey)) {
              state.bacnetPointArrayElementResults.delete(arrayKey);
              renderNodeDetails(managerNode); return;
            }
            expand.disabled=true; expand.textContent="Reading elements…";
            try { await expandBacnetPointArray(managerNode,detail.context,object,propertyId); }
            catch(error) { if(!isAbortError(error)) setStatus("BACnet ARRAY: "+error.message); }
            finally { expand.disabled=false; }
          });
          indexCell.append(expand);
          propertyBody.append(propertyRow,elementRow);
        } else {
          indexCell.textContent="—";
          propertyBody.append(propertyRow);
        }
        propertyRow.append(indexCell,valueCell,descriptionCell);
      }
      propertyTable.append(propertyBody); branch.append(propertyTable);
      if(facets) {
        const note=document.createElement("p"); note.className="notice";
        note.textContent="Niagara Facet Control применён к строкам: no → none, units → units, остальные → все доступные (priPV отдельно).";
        branch.append(note);
      }
      const priority=state.bacnetPriorityArrayResults.get(branchKey);
      if(priority) {
        const note=document.createElement("p"); note.className="notice";
        const probe=priority.result.worker?.result||{};
        const state=probe.state==="present"&&probe.supported===true
          ?"present":probe.state==="absent"&&probe.supported===false
            ?"absent":"unknown";
        note.textContent="Priority_Array (87): "+({
          present:"чтение успешно — свойство поддерживается",
          absent:"свойство явно отсутствует (UNKNOWN_PROPERTY)",
          unknown:"состояние не подтверждено — запись закрыта"
        }[state]);
        branch.append(note);
      }
      addBacnetPointImportForm(managerNode,branch,entry,detail,resultRows,branchKey);
    }
  }
  table.append(tbody); host.append(table);
}
async function discoverBacnetSchedulesFromManager(managerNode,notice,offset=0,previousObjects=[],previousErrors=0) {
  const context=await resolveBacnetDeviceContext(managerNode);
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/schedules/discover",
    {device_instance:context.deviceInstance,offset,limit:8}
  );
  if(state.projectId!==context.projectId) return;
  const page=result.schedule_discovery?.result;
  if(!page) throw new Error("Supervisor не вернул страницу Schedule discovery.");
  const objects=[...previousObjects,...(page.objects||[])];
  const payload={
    ...page,
    objects,
    schedule_count:objects.filter(item=>item.object_type===17).length,
    calendar_count:objects.filter(item=>item.object_type===6).length,
    property_error_count:previousErrors+Number(page.property_error_count||0)
  };
  state.bacnetScheduleResults.set(managerNode.node_id,{
    context,result,payload,nextOffset:page.next_offset,complete:page.complete
  });
  notice.textContent="Niagara Schedule discovery: "
    +String(payload.schedule_count)+" Schedule, "
    +String(payload.calendar_count)+" Calendar. "
    +(page.complete?"Список прочитан полностью.":"Прочитана часть списка; доступна следующая страница.")
    +" Импорт в Station пока не выполнялся.";
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
  setStatus("BACnet Schedule Import · Object_List offset "+String(page.page_offset),true);
}
async function readBacnetScheduleDetailsFromManager(managerNode,context,item,exceptionOffset=0) {
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/schedules/details",
    {
      device_instance:context.deviceInstance,
      object_instance:item.object_instance,
      exception_offset:exceptionOffset,
      exception_limit:8
    }
  );
  if(state.projectId!==context.projectId) return;
  const page=result.schedule_details?.result;
  if(!page) throw new Error("Supervisor не вернул Schedule detail page.");
  const key=managerNode.node_id+":"+String(item.object_instance);
  const previous=state.bacnetScheduleDetailResults.get(key);
  const events=[...(previous?.payload?.exception_events||[]),...(page.exception_events||[])];
  state.bacnetScheduleDetailResults.set(key,{
    result,
    payload:{...page,exception_events:events},
    nextOffset:page.exception_next_offset,
    complete:page.exception_complete
  });
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
  setStatus("BACnet Schedule "+String(item.object_instance)+" · exceptions "+String(events.length),true);
}
async function refreshBacnetScheduleManager(context,managerNode) {
  await openProject(context.projectId);
  await revealDriverDevice(
    context.projectId,context.appId,context.stationId,context.networkId,context.driverId
  );
  await expandTreeNode(managerNode.node_id);
}
async function importBacnetScheduleFromManager(managerNode,context,item,notice) {
  if(item.object_type!==17) throw new Error("Import is available only for BACnet Schedule objects.");
  const detailKey=managerNode.node_id+":"+String(item.object_instance);
  const detailEntry=state.bacnetScheduleDetailResults.get(detailKey);
  if(!detailEntry?.complete) throw new Error("Read the complete Weekly_Schedule and Exception_Schedule before importing.");
  const discovered=state.bacnetScheduleResults.get(managerNode.node_id);
  const calendarCandidates=bacnetScheduleCalendarCandidates(
    context,detailEntry.payload,discovered,state.nodes
  );
  const transactionId="bacnet-schedule-"+crypto.randomUUID().replaceAll("-","");
  const scheduleId="bacnet.schedule."+String(context.deviceInstance)+"."+String(item.object_instance);
  const scheduleName=String(item.name?.value??item.name?.typed_value?.value??("Schedule "+item.object_instance));
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/schedules/import",
    {
      transaction_id:transactionId,
      device_id:context.deviceId,
      schedule_id:scheduleId,
      schedule_name:scheduleName,
      device_instance:context.deviceInstance,
      object_instance:item.object_instance,
      calendars:calendarCandidates
    }
  );
  if(state.projectId!==context.projectId) return;
  state.bacnetScheduleImportResults.set(detailKey,result);
  notice.textContent="Schedule "+scheduleName+" and "+String(result.calendar_ids?.length||0)
    +" referenced Calendar(s) imported atomically into canonical Station. Generation: "+String(result.generation);
  await refreshBacnetScheduleManager(context,managerNode);
  setStatus("BACnet Schedule + Calendar import committed · "+String(item.object_instance),true);
}
async function importBacnetCalendarFromManager(managerNode,context,item,notice) {
  if(Number(item.object_type)!==6) throw new Error("Calendar import requires a BACnet Calendar object.");
  const candidate=bacnetCalendarImportCandidate(context,item);
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/schedules/calendars/import",
    {
      transaction_id:"bacnet-calendar-"+crypto.randomUUID().replaceAll("-",""),
      device_id:context.deviceId,
      device_instance:context.deviceInstance,
      ...candidate
    }
  );
  if(state.projectId!==context.projectId) return;
  state.bacnetCalendarImportResults.set(
    managerNode.node_id+":"+String(item.object_instance),result
  );
  notice.textContent="Calendar "+candidate.calendar_name+" imported into canonical Station. Generation: "+String(result.generation);
  await refreshBacnetScheduleManager(context,managerNode);
  setStatus("BACnet Calendar imported into Station · "+String(item.object_instance),true);
}
async function readBacnetCalendarDetailsFromManager(managerNode,context,item,offset=0) {
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/schedules/calendar-details",
    {device_instance:context.deviceInstance,object_instance:item.object_instance,offset,limit:8}
  );
  if(state.projectId!==context.projectId) return;
  const page=result.calendar_details?.result;
  if(!page) throw new Error("Supervisor не вернул Calendar Date_List page.");
  const key=managerNode.node_id+":"+String(item.object_instance);
  const previous=state.bacnetCalendarDetailResults.get(key);
  const entries=[...(previous?.payload?.entries||[]),...(page.entries||[])];
  state.bacnetCalendarDetailResults.set(key,{
    result,
    payload:{...page,entries},
    nextOffset:page.entry_next_offset,
    complete:page.entry_complete
  });
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
  setStatus("BACnet Calendar "+String(item.object_instance)+" · dates "+String(entries.length),true);
}
function addBacnetScheduleTable(managerNode,host,entry,notice) {
  const payload=entry.payload;
  if(!payload) return;
  const title=document.createElement("h3");title.className="section-title";
  title.textContent="BACnet Schedule / Calendar candidates";host.append(title);
  const summary=document.createElement("p");summary.className="notice";
  summary.textContent="Protocol Revision "+String(payload.protocol_revision)
    +" · Schedule "+String(payload.schedule_count)
    +" · Calendar "+String(payload.calendar_count)
    +" · property read errors "+String(payload.property_error_count||0);
  host.append(summary);
  const table=document.createElement("table");table.className="data-table";
  const head=document.createElement("thead"),header=document.createElement("tr");
  for(const label of ["Object","Instance","Name","Inferred value","Evidence","Weekly / Exception"]) {
    const th=document.createElement("th");th.textContent=label;header.append(th);
  }
  head.append(header);table.append(head);
  const body=document.createElement("tbody");
  for(const item of payload.objects||[]) {
    const tr=document.createElement("tr");
    const values=[
      item.object_type===17?"Schedule":item.object_type===6?"Calendar":String(item.object_type),
      item.object_instance,
      item.name?.value??item.name?.typed_value?.value??"—",
      item.inferred_value_kind||"—",
      item.type_evidence||"—"
    ];
    for(const value of values) {
      const td=document.createElement("td");td.textContent=String(value??"—");tr.append(td);
    }
    const detailCell=document.createElement("td");
    const detailKey=managerNode.node_id+":"+String(item.object_instance);
    const detailEntry=state.bacnetScheduleDetailResults.get(detailKey);
    if(detailEntry) {
      const detail=detailEntry.payload;
      detailCell.textContent="Default: "+JSON.stringify(detail?.schedule_default?.typed_value?.value
          ??detail?.schedule_default?.status??"—")
        +" | Present: "+JSON.stringify(detail?.present_value?.typed_value?.value
          ??detail?.present_value?.status??"—")
        +" | Weekly: "+JSON.stringify(detail?.weekly_schedule?.typed_value?.value
          ??detail?.weekly_schedule?.status??"—")
        +" | References: "+JSON.stringify(detail?.reference_list?.typed_value?.value
          ??detail?.reference_list?.status??"—")
        +" | Exceptions: "+JSON.stringify(detail?.exception_events||[]);
      if(detailEntry.complete && item.object_type===17) {
        const imported=state.bacnetScheduleImportResults.get(detailKey);
        if(imported) {
          const importedNote=document.createElement("span");
          importedNote.className="notice";importedNote.textContent="Imported · "+String(imported.generation);
          detailCell.append(importedNote);
        } else if(!["boolean","numeric","enumerated","string"].includes(item.inferred_value_kind)) {
          const blocked=document.createElement("span");
          blocked.className="notice";
          blocked.textContent="No matchable Niagara Schedule component type; import is blocked.";
          detailCell.append(blocked);
        } else {
          const importButton=document.createElement("button");importButton.type="button";
          importButton.className="discovery-action";importButton.textContent="Import "+item.inferred_value_kind+" Schedule";
          importButton.addEventListener("click",async()=>{
            importButton.disabled=true;importButton.textContent="Importing…";
            try { await importBacnetScheduleFromManager(managerNode,entry.context,item,notice); }
            catch(error) { if(!isAbortError(error)) {notice.textContent="Schedule import failed: "+error.message;setStatus("BACnet Schedule Import: "+error.message);} }
            finally {importButton.disabled=false;importButton.textContent="Import "+item.inferred_value_kind+" Schedule";}
          });
          detailCell.append(importButton);
        }
      }
      if(!detailEntry.complete) {
        const nextException=document.createElement("button");nextException.type="button";
        nextException.className="secondary-button";nextException.textContent="Read next exceptions";
        nextException.addEventListener("click",async()=>{
          nextException.disabled=true;nextException.textContent="Reading…";
          try { await readBacnetScheduleDetailsFromManager(
            managerNode,entry.context,item,detailEntry.nextOffset
          ); }
          catch(error) { if(!isAbortError(error)) detailCell.textContent="Exception read failed: "+error.message; }
          finally {nextException.disabled=false;nextException.textContent="Read next exceptions";}
        });
        detailCell.append(nextException);
      }
    } else if(item.object_type===17) {
      const read=document.createElement("button");read.type="button";
      read.className="secondary-button";read.textContent="Read details";
      read.addEventListener("click",async()=>{
        read.disabled=true;read.textContent="Reading…";
        try {
          await readBacnetScheduleDetailsFromManager(managerNode,entry.context,item,0);
        } catch(error) {
          if(!isAbortError(error)) {detailCell.textContent="Read failed: "+error.message;setStatus("Schedule details: "+error.message);}
        } finally {read.disabled=false;read.textContent="Read details";}
      });
      detailCell.append(read);
    } else if(item.object_type===6) {
      const calendarKey=managerNode.node_id+":"+String(item.object_instance);
      const calendarEntry=state.bacnetCalendarDetailResults.get(calendarKey);
      if(calendarEntry) {
        detailCell.textContent=(calendarEntry.payload.entries||[]).map(row=>
          "Date_List["+String(row.array_index)+"]: "
            +JSON.stringify(row.typed_value?.value??row.status)
        ).join(" · ")||"Calendar Date_List is empty.";
        if(!calendarEntry.complete) {
          const nextCalendar=document.createElement("button");nextCalendar.type="button";
          nextCalendar.className="secondary-button";nextCalendar.textContent="Read next dates";
          nextCalendar.addEventListener("click",async()=>{
            nextCalendar.disabled=true;nextCalendar.textContent="Reading…";
            try { await readBacnetCalendarDetailsFromManager(
              managerNode,entry.context,item,calendarEntry.nextOffset
            ); }
            catch(error) { if(!isAbortError(error)) detailCell.textContent="Calendar read failed: "+error.message; }
            finally {nextCalendar.disabled=false;nextCalendar.textContent="Read next dates";}
          });
          detailCell.append(nextCalendar);
        }
        if(calendarEntry.complete) {
          const imported=state.bacnetCalendarImportResults.get(calendarKey);
          if(imported) {
            const importedNote=document.createElement("span");
            importedNote.className="notice";
            importedNote.textContent="Imported · "+String(imported.generation);
            detailCell.append(importedNote);
          } else {
            const importCalendar=document.createElement("button");importCalendar.type="button";
            importCalendar.className="discovery-action";
            importCalendar.textContent="Import Calendar into Station";
            importCalendar.addEventListener("click",async()=>{
              importCalendar.disabled=true;importCalendar.textContent="Importing…";
              try { await importBacnetCalendarFromManager(managerNode,entry.context,item,notice); }
              catch(error) {
                if(!isAbortError(error)) {
                  notice.textContent="Calendar import failed: "+error.message;
                  setStatus("BACnet Calendar Import: "+error.message);
                }
              } finally {
                importCalendar.disabled=false;
                importCalendar.textContent="Import Calendar into Station";
              }
            });
            detailCell.append(importCalendar);
          }
        }
      } else {
        const readCalendar=document.createElement("button");readCalendar.type="button";
        readCalendar.className="secondary-button";readCalendar.textContent="Read Calendar dates";
        readCalendar.addEventListener("click",async()=>{
          readCalendar.disabled=true;readCalendar.textContent="Reading…";
          try { await readBacnetCalendarDetailsFromManager(managerNode,entry.context,item,0); }
          catch(error) { if(!isAbortError(error)) {detailCell.textContent="Calendar read failed: "+error.message;setStatus("Calendar details: "+error.message);} }
          finally {readCalendar.disabled=false;readCalendar.textContent="Read Calendar dates";}
        });
        detailCell.append(readCalendar);
      }
    }
    tr.append(detailCell);
    body.append(tr);
  }
  table.append(body);host.append(table);
  if(!entry.complete && Number.isInteger(entry.nextOffset)) {
    const next=document.createElement("button");next.type="button";
    next.className="secondary-button";next.textContent="Read next Schedule page";
    next.addEventListener("click",async()=>{
      next.disabled=true;next.textContent="Reading…";
      try { await discoverBacnetSchedulesFromManager(
        managerNode,notice,entry.nextOffset,payload.objects||[],payload.property_error_count||0
      ); }
      catch(error) { if(!isAbortError(error)) notice.textContent="Schedule page failed: "+error.message; }
      finally { next.disabled=false;next.textContent="Read next Schedule page"; }
    });
    host.append(next);
  }
}
export function bacnetTrendLogCandidates(objects) {
  const seen=new Set();
  return (Array.isArray(objects)?objects:[]).filter(item=>{
    const type=Number(item?.object_type),instance=Number(item?.object_instance);
    if((type!==20&&type!==27)||!Number.isInteger(instance)||instance<0||instance>4194302) return false;
    const key=type+":"+instance;
    if(seen.has(key)) return false;
    seen.add(key);return true;
  }).map(item=>({
    object_type:Number(item.object_type),
    object_instance:Number(item.object_instance),
    name:String(item.name?.value??item.object_name?.value??item.name??("Trend Log "+item.object_instance))
  }));
}
async function discoverBacnetTrendLogsFromManager(managerNode,form,notice,select) {
  const context=await resolveBacnetDeviceContext(managerNode);
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/points/learn",
    {device_instance:context.deviceInstance}
  );
  if(state.projectId!==context.projectId) return;
  const objects=result.worker?.result?.objects;
  if(!Array.isArray(objects)) throw new Error("BACnet Learn не вернул Object_List для TrendLog discovery.");
  const candidates=bacnetTrendLogCandidates(objects);
  state.bacnetHistoryDiscoverResults.set(managerNode.node_id,{context,candidates,result});
  select.replaceChildren();
  const placeholder=document.createElement("option");placeholder.value="";placeholder.textContent="Select discovered TrendLog…";select.append(placeholder);
  for(const item of candidates) {
    const option=document.createElement("option");
    option.value=item.object_type+":"+item.object_instance;
    option.textContent=item.name+" · "+(item.object_type===20?"TrendLog":"TrendLogMultiple")+" · "+item.object_instance;
    select.append(option);
  }
  if(candidates.length===1) {
    select.value=candidates[0].object_type+":"+candidates[0].object_instance;
    form.querySelector("[name=object_type]").value=String(candidates[0].object_type);
    form.querySelector("[name=object_instance]").value=String(candidates[0].object_instance);
  }
  notice.textContent="Niagara Discover TrendLogs: найдено "+candidates.length
    +" объектов (TrendLog 20 / TrendLogMultiple 27) из "+objects.length+" BACnet объектов.";
  setStatus("BACnet History Manager · TrendLogs: "+candidates.length,true);
}
async function importBacnetHistoryFromManager(managerNode,form,notice) {
  const context=await resolveBacnetDeviceContext(managerNode);
  const objectType=Number(form.querySelector("[name=object_type]").value);
  const objectInstance=Number(form.querySelector("[name=object_instance]").value);
  const firstSequence=Number(form.querySelector("[name=first_sequence]").value);
  const count=Number(form.querySelector("[name=count]").value);
  if(!Number.isInteger(objectInstance)||objectInstance<0||objectInstance>4194302
      ||!Number.isInteger(firstSequence)||firstSequence<1||firstSequence>4294967295
      ||!Number.isInteger(count)||count<1||count>512) {
    throw new Error("Проверьте Object Instance, First Sequence и Count (1–512).");
  }
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(context.projectId)
      +"/applications/"+encodeURIComponent(context.appId)
      +"/stations/"+encodeURIComponent(context.stationId)
      +"/drivers/"+encodeURIComponent(context.driverId)+"/history/read-range",
    {device_instance:context.deviceInstance,object_type:objectType,
      object_instance:objectInstance,first_sequence:firstSequence,count}
  );
  if(state.projectId!==context.projectId) return;
  state.bacnetHistoryResults.set(managerNode.node_id,{context,request:{objectType,objectInstance,firstSequence,count},result});
  notice.textContent="ReadRange завершён: "+String(result.history_import?.pages_read||1)
    +" страниц, сохранено записей: "+String(result.archive?.appended_records||0)+". Обновляю Station History…";
  // The import endpoint may consume up to three protocol pages in one call.
  // Read the durable archive back so the manager displays every committed
  // record, not merely the final worker page returned by the importer.
  await readBacnetHistoryArchiveFromManager(managerNode,form,notice);
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
}
export function bacnetHistoryDatumLabel(tag) {
  return ({
    0:"Log Status",
    1:"Boolean Trend Record",
    2:"Numeric Trend Record",
    3:"Enum Trend Record",
    4:"Unsigned Trend Record",
    5:"Signed Trend Record",
    6:"BitString Trend Record",
    7:"Null Trend Record",
    8:"Failure Trend Record",
    9:"Time Change Record",
    10:"Any Trend Record"
  })[Number(tag)]||"Unknown BACnet Log Datum";
}
function addBacnetHistoryTable(managerNode,host,entry) {
  const payload=entry.result.worker?.result;
  const records=payload?.records||[];
  const title=document.createElement("h3");title.className="section-title";title.textContent="BACnet Trend Log Records";host.append(title);
  const table=document.createElement("table");table.className="data-table";
  const head=document.createElement("thead"),header=document.createElement("tr");
  for(const label of ["Sequence","Timestamp","Datum","Value","Status Flags"]) {
    const th=document.createElement("th");th.textContent=label;header.append(th);
  }
  head.append(header);table.append(head);
  const body=document.createElement("tbody");
  for(const record of records) {
    const tr=document.createElement("tr");
    const timestamp=record.timestamp||{};
    const date=[timestamp.year,timestamp.month,timestamp.day].join("-")
      +" "+[timestamp.hour,timestamp.minute,timestamp.second].map(v=>String(v??0).padStart(2,"0")).join(":");
    for(const value of [record.sequence,date,record.datum_tag,JSON.stringify(record.value),record.status_flags]) {
      const td=document.createElement("td");td.textContent=String(value??"—");tr.append(td);
    }
    body.append(tr);
  }
  table.append(body);host.append(table);
  if(payload && records.length
      && (payload.more_items===true || payload.includes_last_item===false)) {
    const next=document.createElement("button");next.type="button";
    next.className="secondary-button";next.textContent="Read next Trend Log page";
    next.addEventListener("click",async()=>{
      const form=host.querySelector("form.manager-command-form");
      const note=host.querySelector(".notice");
      const first=Number(payload.first_sequence);
      const count=Number(payload.item_count);
      if(!form || !note || !Number.isInteger(first) || !Number.isInteger(count) || count<1) return;
      let nextSequence=first;for(let i=0;i<count;i++) nextSequence=nextSequence===4294967295?1:nextSequence+1;
      form.querySelector("[name=first_sequence]").value=String(nextSequence);
      next.disabled=true;next.textContent="ReadRange…";
      try { await importBacnetHistoryFromManager(managerNode,form,note); }
      catch(error) { if(!isAbortError(error)) note.textContent="Next page failed: "+error.message; }
      finally { next.disabled=false;next.textContent="Read next Trend Log page"; }
    });
    host.append(next);
  }
}
async function readBacnetHistoryArchiveFromManager(managerNode,form,notice,cursor=null) {
  const context=await resolveBacnetDeviceContext(managerNode);
  const objectType=Number(form.querySelector("[name=object_type]").value);
  const objectInstance=Number(form.querySelector("[name=object_instance]").value);
  const query=new URLSearchParams({device_instance:String(context.deviceInstance),object_type:String(objectType),object_instance:String(objectInstance),limit:"200"});
  if(cursor) query.set("before_order",String(cursor.before_order));
  const result=await getJson("/api/v1/projects/"+encodeURIComponent(context.projectId)
    +"/applications/"+encodeURIComponent(context.appId)+"/stations/"+encodeURIComponent(context.stationId)
    +"/drivers/"+encodeURIComponent(context.driverId)+"/history/records?"+query.toString());
  if(state.projectId!==context.projectId) return;
  state.bacnetHistoryArchiveResults.set(managerNode.node_id,{context,request:{objectType,objectInstance},result});
  notice.textContent="Station History: загружено "+String(result.records?.length||0)+" архивных записей.";
  if(state.selected?.node_id===managerNode.node_id) renderNodeDetails(managerNode);
}
function addBacnetHistoryArchiveView(managerNode,host,entry) {
  const records=entry.result.records||[];
  const title=document.createElement("h3"); title.className="section-title"; title.textContent="Station History · Trend Log"; host.append(title);
  const numeric=records.filter(record=>[2,4,5].includes(Number(record.datum_tag))).map(record=>{
    const raw=record.value;
    const value=typeof raw==="number"?raw:(typeof raw?.value==="number"?raw.value:NaN);
    return {record,value};
  }).filter(item=>Number.isFinite(item.value));
  if(numeric.length>1) {
    const width=640,height=180,pad=18;
    const values=numeric.map(item=>item.value),min=Math.min(...values),max=Math.max(...values),range=max-min||1;
    const points=numeric.map((item,index)=>{
      const x=pad+(width-2*pad)*(index/(numeric.length-1));
      const y=height-pad-(height-2*pad)*((item.value-min)/range);
      return [x,y];
    });
    const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
    svg.setAttribute("viewBox","0 0 "+width+" "+height); svg.setAttribute("role","img");
    svg.setAttribute("aria-label","Trend Log numeric history plot"); svg.classList.add("history-trend-plot");
    const axis=document.createElementNS(svg.namespaceURI,"path");
    axis.setAttribute("d","M"+pad+" "+pad+" V"+(height-pad)+" H"+(width-pad));
    axis.setAttribute("fill","none"); axis.setAttribute("stroke","currentColor"); axis.setAttribute("stroke-width","1");
    const line=document.createElementNS(svg.namespaceURI,"polyline");
    line.setAttribute("points",points.map(point=>point.join(",")).join(" "));
    line.setAttribute("fill","none"); line.setAttribute("stroke","#333b44"); line.setAttribute("stroke-width","2");
    svg.append(axis,line); host.append(svg);
    const rangeNote=document.createElement("p"); rangeNote.className="notice";
    rangeNote.textContent="Numeric values · min "+min+" · max "+max+" · "+numeric.length+" samples"; host.append(rangeNote);
  } else {
    const note=document.createElement("p"); note.className="notice";
    note.textContent="В архиве недостаточно числовых значений для графика; табличные записи доступны ниже."; host.append(note);
  }
  const table=document.createElement("table"); table.className="data-table";
  const head=document.createElement("thead"),row=document.createElement("tr");
  for(const label of ["Generation","Sequence","Timestamp","Record Type","Value","Status Flags"]) { const th=document.createElement("th"); th.textContent=label; row.append(th); }
  head.append(row); table.append(head);
  const body=document.createElement("tbody");
  for(const record of records) {
    const tr=document.createElement("tr"),timestamp=record.timestamp||{};
    const date=[timestamp.year,timestamp.month,timestamp.day].join("-")+" "+[timestamp.hour,timestamp.minute,timestamp.second].map(value=>String(value??0).padStart(2,"0")).join(":");
    for(const value of [record.runtime_generation,record.sequence,date,bacnetHistoryDatumLabel(record.datum_tag),JSON.stringify(record.value),record.status_flags]) {
      const td=document.createElement("td"); td.textContent=String(value??"—"); tr.append(td);
    }
    body.append(tr);
  }
  table.append(body); host.append(table);
  if(entry.result.next_cursor) {
    const next=document.createElement("button"); next.type="button"; next.className="secondary-button"; next.textContent="Read older archived records";
    next.addEventListener("click",async()=>{
      const form=host.querySelector("form.manager-command-form"),notice=host.querySelector(".notice");
      if(!form||!notice)return;
      next.disabled=true;
      try { await readBacnetHistoryArchiveFromManager(managerNode,form,notice,entry.result.next_cursor); }
      catch(error) { if(!isAbortError(error)) notice.textContent="Archive query failed: "+error.message; }
      finally { next.disabled=false; }
    });
    host.append(next);
  }
}
async function timeSynchronizeBacnetFromManager(node,mode,scope,note) {
  const match=(node.parent_id||"").match(
    /^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/
  );
  if(!match || !node.node_id.endsWith("/manager/bacnet-device-manager")) {
    throw new Error("Не удалось определить BACnetNetwork для Time Synchronization.");
  }
  const projectId=state.projectId;
  const [,appId,stationId,networkId,driverId]=match;
  const detail=await getJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/networks/"+encodeURIComponent(networkId)
      +"/drivers/"+encodeURIComponent(driverId)
  );
  if(detail.manifest?.protocol!=="bacnet" || detail.driver?.transport?.kind!=="ip") {
    throw new Error("Time Synchronization доступна только для BACnet/IP Driver.");
  }
  if(scope==="global_broadcast" && !window.confirm(
    "Отправить BACnet time synchronization в GLOBAL BROADCAST?\n"
      +"Команда может изменить часы нескольких устройств в сети."
  )) return;
  const response=await postJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/drivers/"+encodeURIComponent(driverId)+"/device-manager/time-synchronize",
    {mode,scope}
  );
  if(state.projectId!==projectId) return;
  const result=response.time_synchronization||{};
  const sent=result.sent??result.sent_count??result.recipients_sent;
  note.textContent="Time Synchronization отправлена. Режим: "
    +(mode==="utc"?"UTC":"Local")
    +"; область: "+(scope==="global_broadcast"?"Global Broadcast":"Local Network Ports")
    +(sent===undefined?"":"; отправлено: "+String(sent))+".";
  setStatus("BACnet Time Synchronization · "+mode+" · "+scope,true);
}
function addBacnetTimeSyncForm(node,host,note) {
  const title=document.createElement("h4");
  title.textContent="Time Synchronization · Niagara Device Manager";
  host.append(title);
  const form=document.createElement("form");
  form.className="manager-command-form";
  const field=(captionText,values)=>{
    const label=document.createElement("label");
    label.className="manager-command-field";
    const caption=document.createElement("span");
    caption.textContent=captionText;
    const select=document.createElement("select");
    for(const [value,labelText] of values) {
      const option=document.createElement("option");
      option.value=value;option.textContent=labelText;select.append(option);
    }
    label.append(caption,select);form.append(label);return select;
  };
  const mode=field("Time Mode",[["local","Local Time"],["utc","UTC Time"]]);
  const scope=field("Recipient Scope",[
    ["local_network_ports","Local Network Ports"],
    ["global_broadcast","Global Broadcast"]
  ]);
  const submit=document.createElement("button");
  submit.type="submit";submit.className="discovery-action";
  submit.textContent="Synchronize Time";
  form.append(submit);
  const hint=document.createElement("p");
  hint.className="notice";
  hint.textContent="Команда требует отдельного права bacnet.time_sync. Global Broadcast всегда запрашивает дополнительное подтверждение.";
  host.append(form,hint);
  form.addEventListener("submit",async event=>{
    event.preventDefault();
    submit.disabled=true;submit.textContent="Synchronizing…";
    try {
      await timeSynchronizeBacnetFromManager(node,mode.value,scope.value,note);
    } catch(error) {
      if(!isAbortError(error)) {
        note.textContent="Time Synchronization не выполнена: "+error.message;
        setStatus("BACnet Time Synchronization: "+error.message);
      }
    } finally {submit.disabled=false;submit.textContent="Synchronize Time";}
  });
}

function addBacnetManagerDetails(node,host) {
  const title=document.createElement("h3"); title.className="section-title"; title.textContent="Niagara BACnet Manager"; host.append(title);
  const note=document.createElement("p"); note.className="notice";
  if(node.node_id.endsWith("/manager/bacnet-device-manager")) {
    note.textContent="Discovery использует существующий Engineering API → Rust Supervisor → BACnet C Worker. Наблюдения попадут в Discovery Inbox; добавление устройства остаётся отдельной операцией.";
    const button=document.createElement("button"); button.type="button"; button.className="discovery-action";
    button.textContent="Обнаружить BACnet устройства";
    button.addEventListener("click",async()=>{
      button.disabled=true; button.textContent="Обнаружение…";
      try { await discoverBacnetFromManager(node); }
      catch(error) { if(!isAbortError(error)) { note.textContent="Discovery не выполнен: "+error.message; setStatus("BACnet Discovery: "+error.message); } }
      finally { button.disabled=false; button.textContent="Повторить BACnet Discovery"; }
    });
    host.append(note,button);
    addBacnetWhoHasForm(node,host,note);
    addBacnetChangeDeviceIdForm(node,host,note);
    addBacnetTimeSyncForm(node,host,note);
  } else if(node.node_id.endsWith("/manager/bacnet-point")) {
    note.textContent="Point Manager использует Rust Host Control → BACnet C Worker. Learn показывает Object_List, Object_Name и свойства Niagara; Discover выбранной точки использует RPM ALL с metadata fallback.";
    const button=document.createElement("button"); button.type="button";
    button.className="discovery-action"; button.textContent="Learn BACnet points";
    button.addEventListener("click",async()=>{
      button.disabled=true; button.textContent="Learn…";
      try { await learnBacnetPointsFromManager(node); }
      catch(error) { if(!isAbortError(error)) { note.textContent="Learn не выполнен: "+error.message; setStatus("BACnet Point Learn: "+error.message); } }
      finally { button.disabled=false; button.textContent="Learn BACnet points"; }
    });
    host.append(note,button);
    const learned=state.bacnetPointLearnResults.get(node.node_id);
    if(learned) addBacnetPointLearnTable(node,host,learned);
  } else if(node.node_id.endsWith("/manager/bacnet-schedule-import")) {
    note.textContent="Niagara Schedule Manager: discovery reads Schedule/Calendar objects. Read the complete Weekly_Schedule and Exception_Schedule before Schedule import; referenced Calendars are fetched from Date_List and committed atomically with the Schedule. A Calendar can also be imported separately after reading its complete Date_List. Imports are revision-fenced and never silently replace an existing object.";
    const button=document.createElement("button");button.type="button";
    button.className="discovery-action";button.textContent="Discover BACnet schedules";
    button.addEventListener("click",async()=>{
      button.disabled=true;button.textContent="Schedule discovery…";
      try { await discoverBacnetSchedulesFromManager(node,note,0,[]); }
      catch(error) { if(!isAbortError(error)) {note.textContent="Schedule discovery failed: "+error.message;setStatus("BACnet Schedule Import: "+error.message);} }
      finally { button.disabled=false;button.textContent="Discover BACnet schedules"; }
    });
    host.append(note,button);
    const entry=state.bacnetScheduleResults.get(node.node_id);
    if(entry) addBacnetScheduleTable(node,host,entry,note);
  } else if(node.node_id.endsWith("/manager/bacnet-schedule-export")) {
    note.textContent="Schedule Export follows Niagara WriteProperty targets (Schedule_Default, Weekly_Schedule, Exception_Schedule; Calendar Date_List). Schedule/Calendar writes remain disabled until the same Station command ledger, priority arbitration, fencing, audit and remote readback path is implemented for schedule objects.";
    host.append(note);
  } else if(node.node_id.endsWith("/manager/bacnet-export-manager")) {
    note.textContent="Niagara BACnet Export Manager: Notification Class и Event Enrollment — серверные BACnet-объекты, принадлежащие Station. Их Creator/Delete переходы фиксируются вместе с канонической Station-моделью и аудитом; ссылки Event Enrollment на Notification Class проверяются до commit. Объекты отображаются ниже.";
    host.append(note);
  } else if(node.node_id.endsWith("/manager/bacnet-niagara-log-export-manager")) {
    note.textContent="Niagara Log Export Manager: TrendLog связан с идентификаторами Station History, а не с локальной копией записей. Буфер, режим записи, enable и History bindings сохраняются как единая Station-конфигурация. Ниже показаны созданные TrendLog-объекты; интерактивное редактирование пока не открывается без полного Manager command path.";
    host.append(note);
  } else if(node.node_id.endsWith("/manager/bacnet-history-import")) {
    note.textContent="Niagara TrendLog: C Worker читает Log_Buffer через ReadRange, Rust проверяет sequence/generation и сохраняет записи в Station History. Ниже доступны импорт и чтение архива.";
    const form=document.createElement("form");form.className="manager-command-form";
    const fields=[
      ["object_type","BACnet Object Type","select"],
      ["object_instance","Object Instance","number"],
      ["first_sequence","First Sequence","number"],
      ["count","Records per page","number"]
    ];
    for(const [name,label,type] of fields) {
      const wrap=document.createElement("label");wrap.textContent=label;
      let control;
      if(type==="select") {
        control=document.createElement("select");control.name=name;
        for(const [value,text] of [[20,"Trend Log (20)"],[27,"Trend Log Multiple (27)"]]) {
          const option=document.createElement("option");option.value=String(value);option.textContent=text;control.append(option);
        }
      } else {
        control=document.createElement("input");control.type="number";control.name=name;
        control.min=name==="first_sequence"?"1":"0";control.max=name==="count"?"512":name==="first_sequence"?"4294967295":"4194302";
        control.value=name==="count"?"10":"1";
        if(name==="object_instance") control.value="0";
      }
      wrap.append(control);form.append(wrap);
    }
    const discoveryRow=document.createElement("div");discoveryRow.className="manager-selection-toolbar";
    const discovered=document.createElement("select");discovered.setAttribute("aria-label","Discovered BACnet TrendLogs");
    const placeholder=document.createElement("option");placeholder.value="";placeholder.textContent="Discover TrendLogs to select…";discovered.append(placeholder);
    discovered.addEventListener("change",()=>{
      const [type,instance]=discovered.value.split(":").map(Number);
      if(Number.isInteger(type)&&Number.isInteger(instance)) {
        form.querySelector("[name=object_type]").value=String(type);
        form.querySelector("[name=object_instance]").value=String(instance);
      }
    });
    const discoverButton=document.createElement("button");discoverButton.type="button";
    discoverButton.className="secondary-button";discoverButton.textContent="Discover TrendLogs";
    discoverButton.addEventListener("click",async()=>{
      discoverButton.disabled=true;discoverButton.textContent="Discovering…";
      try { await discoverBacnetTrendLogsFromManager(node,form,note,discovered); }
      catch(error) { if(!isAbortError(error)) {note.textContent="TrendLog discovery failed: "+error.message;setStatus("BACnet TrendLog Discovery: "+error.message);} }
      finally {discoverButton.disabled=false;discoverButton.textContent="Discover TrendLogs";}
    });
    discoveryRow.append(discoverButton,discovered);
    const button=document.createElement("button");button.type="submit";button.className="discovery-action";button.textContent="Read Trend Log page";
    form.append(button);host.append(note,discoveryRow,form);
    form.addEventListener("submit",async event=>{
      event.preventDefault();button.disabled=true;button.textContent="ReadRange…";
      try { await importBacnetHistoryFromManager(node,form,note); }
      catch(error) { if(!isAbortError(error)) {note.textContent="History ReadRange failed: "+error.message;setStatus("BACnet History: "+error.message);} }
      finally {button.disabled=false;button.textContent="Import Trend Log page";}
    });
    const archiveButton=document.createElement("button"); archiveButton.type="button";
    archiveButton.className="secondary-button"; archiveButton.textContent="Read archived Trend Log";
    archiveButton.addEventListener("click",async()=>{
      archiveButton.disabled=true; archiveButton.textContent="Loading archive…";
      try { await readBacnetHistoryArchiveFromManager(node,form,note); }
      catch(error) { if(!isAbortError(error)) note.textContent="Archive query failed: "+error.message; }
      finally { archiveButton.disabled=false; archiveButton.textContent="Read archived Trend Log"; }
    });
    host.append(archiveButton);
    const cached=state.bacnetHistoryResults.get(node.node_id);
    const archived=state.bacnetHistoryArchiveResults.get(node.node_id);
    if(cached && !archived) addBacnetHistoryTable(node,host,cached);
    if(archived) addBacnetHistoryArchiveView(node,host,archived);
  } else {
    note.textContent="Менеджер отображён по Niagara XML; соответствующая операция пока не подключена.";
    host.append(note);
  }
}
async function startBacnetDriverFromTree(node) {
  const match=(node.node_id||"").match(
    /^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/
  );
  if(!match) throw new Error("Не удалось определить Station и BACnet Driver.");
  const projectId=state.projectId;
  const [,appId,stationId,networkId,driverId]=match;
  const detail=await getJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/networks/"+encodeURIComponent(networkId)
      +"/drivers/"+encodeURIComponent(driverId)
  );
  if(detail.manifest?.protocol!=="bacnet") {
    throw new Error("Start доступен только для BACnet Driver.");
  }
  if(!window.confirm("Запустить BACnet Driver «"+node.display_name+"»? Будут восстановлены опрос и COV.")) return;
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/drivers/"+encodeURIComponent(driverId)+"/start",
    {}
  );
  if(result?.state!=="running") throw new Error("Supervisor не подтвердил запуск BACnet worker.");
  setStatus("BACnet Driver запущен · worker "+String(result.worker_id||"")+" · Runtime binding активен",true);
  if(state.projectId===projectId && state.selected?.node_id===node.node_id) {
    renderNodeDetails(node);
    renderInspector(node);
  }
}
async function stopBacnetDriverFromTree(node) {
  const match=(node.node_id||"").match(
    /^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/
  );
  if(!match) throw new Error("Не удалось определить Station и BACnet Driver.");
  const projectId=state.projectId;
  const [,appId,stationId,networkId,driverId]=match;
  const detail=await getJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/networks/"+encodeURIComponent(networkId)
      +"/drivers/"+encodeURIComponent(driverId)
  );
  if(detail.manifest?.protocol!=="bacnet") {
    throw new Error("Stop доступен только для BACnet Driver.");
  }
  if(!window.confirm("Остановить BACnet Driver «"+node.display_name+"»? Опрос и COV будут прекращены.")) return;
  const result=await postJson(
    "/api/v1/projects/"+encodeURIComponent(projectId)
      +"/applications/"+encodeURIComponent(appId)
      +"/stations/"+encodeURIComponent(stationId)
      +"/drivers/"+encodeURIComponent(driverId)+"/stop",
    {}
  );
  if(result?.state!=="stopped") throw new Error("Supervisor не подтвердил остановку BACnet worker.");
  setStatus("BACnet Driver остановлен · worker "+String(result.worker_id||"")+" · процесс завершён",true);
  if(state.projectId===projectId && state.selected?.node_id===node.node_id) {
    renderNodeDetails(node);
    renderInspector(node);
  } else if(state.projectId===projectId && state.selected?.kind==="station") {
    await refreshRuntime();
  }
}
function showContextMenu(node,row,x,y) {
  const menu=$("tree-context-menu"); menu.replaceChildren();
  const addAction=(label,run)=>{
    const button=document.createElement("button"); button.type="button"; button.setAttribute("role","menuitem"); button.textContent=label;
    button.addEventListener("click",async()=>{hideContextMenu();await run();}); menu.append(button);
  };
  addAction("Открыть Property Sheet",()=>selectNode(node,row));
  if(node.has_children) addAction(state.expanded.has(node.node_id)?"Свернуть":"Раскрыть",()=>toggleNode(node,row.parentElement,row,row.querySelector(".twisty")));
  if(node.kind==="bacnet_manager" && node.node_id.endsWith("/manager/bacnet-device-manager")) {
    addAction("Обнаружить BACnet устройства",()=>discoverBacnetFromManager(node).catch(error=>setStatus("BACnet Discovery: "+error.message)));
  }
  if(node.kind==="bacnet_manager" && node.node_id.endsWith("/manager/bacnet-history-import")) {
    addAction("Read BACnet Trend Log",()=>{
      const form=$("detail-content").querySelector("form.manager-command-form");
      const note=$("detail-content").querySelector(".notice");
      return form&&note?importBacnetHistoryFromManager(node,form,note):Promise.reject(new Error("History form unavailable"));
    });
  }
  if(node.kind==="bacnet_manager" && node.node_id.endsWith("/manager/bacnet-point")) {
    addAction("Learn BACnet points",()=>learnBacnetPointsFromManager(node).catch(error=>setStatus("BACnet Point Learn: "+error.message)));
  }
  if(node.kind==="driver_instance") {
    addAction("Запустить BACnet Driver",()=>startBacnetDriverFromTree(node).catch(error=>setStatus("BACnet Start: "+error.message)));
    addAction("Остановить BACnet Driver",()=>stopBacnetDriverFromTree(node).catch(error=>setStatus("BACnet Stop: "+error.message)));
  }
  const separator=document.createElement("div"); separator.className="menu-separator"; menu.append(separator);
  addAction("Копировать Node ID",()=>copyText(node.node_id));
  addAction("Копировать путь объекта",()=>copyText(nodePath(node)));
  menu.hidden=false;
  const bounds=menu.getBoundingClientRect();
  menu.style.left=`${Math.max(6,Math.min(x||8,window.innerWidth-bounds.width-6))}px`;
  menu.style.top=`${Math.max(6,Math.min(y||8,window.innerHeight-bounds.height-6))}px`;
  menu.querySelector("button")?.focus();
}
function selectNode(node,row) {
  const selectionEpoch = ++state.selectionEpoch;
  const projectId = state.projectId;
  document.querySelectorAll(".tree-row.selected").forEach(el=>el.classList.remove("selected"));
  row.classList.add("selected");
  state.selected=node;
  $("detail-title").textContent=node.display_name;
  $("detail-subtitle").textContent=labelFor(node.kind);
  $("current-path").textContent=nodePath(node);
  $("refresh-runtime").disabled=!selectedRuntimeIdentity(node);
  renderNodeDetails(node);
  renderInspector(node);
  if (selectedRuntimeIdentity(node)) startRuntimeAutoRefresh();
  else stopRuntimeAutoRefresh();
  getJson(`/api/v1/projects/${encodeURIComponent(projectId)}/tree/breadcrumbs?node_id=${encodeURIComponent(node.node_id)}`).then(path=>{ if(state.projectId===projectId && state.selectionEpoch===selectionEpoch && state.selected?.node_id===node.node_id) $("current-path").textContent=path.map(item=>item.display_name).join(" / "); }).catch(()=>{});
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
function renderNiagaraEvidence(container,node) {
  const componentTypes=node.niagara_component_type_ids||[];
  if(componentTypes.length) addMeta(container,[["Niagara component types",componentTypes.join(", ")]]);
  const extensions=node.niagara_extensions||[];
  if(!extensions.length) return;
  const title=document.createElement("h3");title.className="section-title";title.textContent="Niagara XML manager registrations";container.append(title);
  const note=document.createElement("p");note.className="notice";note.textContent="Источник: agent/on в модульных XML Niagara. Это происхождение регистрации, не разрешение AVIC RBAC и не подтверждение готовности команды.";container.append(note);
  for(const extension of extensions) {
    const heading=document.createElement("h4");heading.textContent=extension.manager_name;container.append(heading);
    addMeta(container,[["Module",extension.module_id+(extension.module_version?" "+extension.module_version:"")],["Class",extension.class_name],["Niagara permission metadata",extension.required_permissions],["Source",extension.source_path],["Source blob",extension.source_blob_sha]]);
  }
}
function renderInspector(node) {
  const host=$("inspector-content");host.replaceChildren();
  const dl=document.createElement("dl");dl.className="meta-grid";
  const entries=[["Name",node.display_name],["Type",node.kind],["Node ID",node.node_id],["Parent",node.parent_id],["Revision",node.object_revision],["State",node.config_state],["Device origin",node.device_origin]];
  for(const [key,value] of entries){const dt=document.createElement("dt");dt.textContent=key;const dd=document.createElement("dd");dd.textContent=value===null||value===undefined?"—":String(value);dl.append(dt,dd);}
  host.append(dl);
  renderNiagaraEvidence(host,node);
}

function stationFilesPath(node) {
  const match=node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)$/);
  if(!match) return null;
  return "/api/v1/projects/"+encodeURIComponent(state.projectId)
    +"/applications/"+encodeURIComponent(match[1])
    +"/stations/"+encodeURIComponent(match[2])+"/files";
}
async function loadStationFiles(node,host) {
  const path=stationFilesPath(node);
  if(!path) return;
  const title=document.createElement("h3");title.className="section-title";title.textContent="Station File Manager";
  const note=document.createElement("p");note.className="notice";note.textContent="Загрузка канонических Station File Resources…";
  host.append(title,note);
  const epoch=state.viewEpoch,projectId=state.projectId;
  try {
    const files=await getJson(path);
    if(!isCurrentView(epoch)||state.projectId!==projectId||state.selected?.node_id!==node.node_id||!host.isConnected)return;
    note.textContent=files.length?("Файлов: "+files.length):"Station пока не содержит файлов.";
    if(!files.length)return;
    const table=document.createElement("table");table.className="runtime-table";
    const head=document.createElement("thead"),headRow=document.createElement("tr");
    for(const label of ["Ord","Name","Type","Size","Revision","Access"]) {const th=document.createElement("th");th.textContent=label;headRow.append(th);}
    head.append(headRow);table.append(head);
    const body=document.createElement("tbody");
    for(const file of files) {
      const row=document.createElement("tr");
      for(const value of [file.file_ord,file.name,file.mime_type,String(file.size_bytes)+" B",String(file.revision),file.read_only?"Read only":"Read / Write"]) {
        const cell=document.createElement("td");cell.textContent=value;row.append(cell);
      }
      body.append(row);
    }
    table.append(body);host.append(table);
  } catch(error) {
    if(!isAbortError(error)&&isCurrentView(epoch)&&state.projectId===projectId&&state.selected?.node_id===node.node_id&&host.isConnected) {
      note.textContent=error.status===403
        ?"Нет разрешения engineering.tree.read для File Manager."
        :"Station File Manager API недоступен: "+error.message;
    }
  }
}
function renderNodeDetails(node) {
  const host=$("detail-content");host.replaceChildren();
  const heading=document.createElement("div");heading.className="object-heading";
  const icon=document.createElement("span");icon.className="object-icon";icon.textContent=iconFor(node.kind);
  const titles=document.createElement("div");const h=document.createElement("h2");h.textContent=node.display_name;
  const p=document.createElement("p");p.textContent=labelFor(node.kind);titles.append(h,p);heading.append(icon,titles);host.append(heading);
  addMeta(host,[["Node ID",node.node_id],["Parent ID",node.parent_id],["Kind",node.kind],["Object revision",node.object_revision],["Project revision",node.project_revision],["Configuration",node.config_state],["Device origin",node.device_origin],["Capabilities",(node.capabilities||[]).join(", ")]]);
  renderNiagaraEvidence(host,node);
  if(node.kind==="station") {
    const key=stationKey(node.node_id);
    const cached=key?state.runtimeByStation.get(key):null;
    if(cached) renderRuntime(host,cached);
    else {const note=document.createElement("p");note.className="notice";note.textContent="Runtime ещё не запрошен. Нажмите «Обновить Runtime». Для чтения необходимы engineering.tree.read и engineering.runtime.read.";host.append(note);}
    void loadStationFiles(node,host);
  }
  if(node.kind==="driver_instance" || node.kind==="bacnet_network") {
    const title=document.createElement("h3"); title.className="section-title"; title.textContent=node.kind==="bacnet_network"?"BACnet Network Interface":"Driver Interface"; host.append(title);
    const note=document.createElement("p"); note.className="notice"; note.textContent="Загрузка канонической конфигурации драйвера из Rust Engineering API…"; host.append(note);
    loadDriverInterface(node,host,note);
  }
  if(node.kind==="network") {
    const title=document.createElement("h3"); title.className="section-title"; title.textContent="Network Interface"; host.append(title);
    const note=document.createElement("p"); note.className="notice"; note.textContent="Драйверы и устройства отображаются только если они сохранены в Station-модели. Параметры транспорта и состояние канала показываются после подключения соответствующего Rust API."; host.append(note);
  }
  if(node.kind==="bacnet_network") {
    const title=document.createElement("h3");title.className="section-title";title.textContent="BACnet Network";host.append(title);
    const note=document.createElement("p");note.className="notice";note.textContent="Иерархия Niagara: BACnetNetwork → Devices → Device → Points. Общий Station Network остаётся внутренним контекстом транспорта и конфигурации.";host.append(note);
  }
  if(node.kind==="bacnet_manager") addBacnetManagerDetails(node,host);
  if(node.kind==="discovery_observation") renderDiscoveryObservation(node,host);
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
function renderDiscoveryObservation(node,host) {
  const match=node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)\/discovery-inbox\/observation\/([^/]+)$/);
  if(!match) return;
  const [,appId,stationId,observationId]=match;
  const context=state.discoveryContexts.get(observationId);
  const title=document.createElement("h3");
  title.className="section-title";
  title.textContent="Discovery candidate";
  host.append(title);
  const observedAt=node.discovery_observed_at_unix_ms
    ?new Date(node.discovery_observed_at_unix_ms).toLocaleString(): "—";
  const confidence=node.discovery_confidence_basis_points===undefined
    || node.discovery_confidence_basis_points===null
    ?"—":(Number(node.discovery_confidence_basis_points)/100).toFixed(2)+"% (discovery score)";
  addMeta(host,[
    ["Protocol",node.discovery_protocol||"—"],
    ["Protocol address",node.protocol_address||"—"],
    ["Observed at",observedAt],
    ["Discovery confidence",confidence],
    ["Identity verification","Not verified"]
  ]);
  const evidence=Array.isArray(node.discovery_identity_evidence)
    ?node.discovery_identity_evidence:[];
  const evidenceTitle=document.createElement("h4");
  evidenceTitle.textContent="Device identity evidence";
  host.append(evidenceTitle);
  const evidenceTable=document.createElement("table");
  evidenceTable.className="driver-detail-table";
  const evidenceHead=document.createElement("tr");
  for(const label of ["Field","Value","Source"]) {
    const th=document.createElement("th");th.textContent=label;evidenceHead.append(th);
  }
  const evidenceThead=document.createElement("thead");evidenceThead.append(evidenceHead);
  evidenceTable.append(evidenceThead);
  const evidenceBody=document.createElement("tbody");
  const evidenceLabels={
    manufacturer:"Manufacturer",model:"Model",firmware:"Firmware",
    vendor_identifier:"Vendor ID",product_identifier:"Product ID",
    object_name:"Object Name",object_list_count:"Object_List count",
    protocol_services_supported:"Protocol services",
    application_software_version:"Application software",character_set:"Character set"
  };
  for(const item of evidence) {
    const row=document.createElement("tr");
    for(const value of [
      evidenceLabels[item.field]||String(item.field||"—"),
      String(item.value??"—"),String(item.source??"—")
    ]) {
      const cell=document.createElement("td");cell.textContent=value;row.append(cell);
    }
    evidenceBody.append(row);
  }
  if(evidence.length===0) {
    const row=document.createElement("tr"),cell=document.createElement("td");
    cell.colSpan=3;cell.textContent="No identity evidence was captured.";
    row.append(cell);evidenceBody.append(row);
  }
  evidenceTable.append(evidenceBody);host.append(evidenceTable);
  const note=document.createElement("p");
  note.className="notice";
  note.textContent=context
    ?"Проверьте адрес и добавьте найденное устройство в выбранную Network/Driver. Идентичность останется непроверенной до отдельной процедуры подтверждения."
    :"Контекст сканирования этой сессии отсутствует. Повторите Discovery для соответствующего драйвера, чтобы получить свежие Generation и Revision.";
  host.append(note);
  if(!context || context.projectId!==state.projectId || context.appId!==appId || context.stationId!==stationId) return;
  const objectNameEvidence=evidence.find(item=>item.field==="object_name")?.value;
  const deviceInstanceMatch=String(node.protocol_address||"").match(/(?:device:|device-instance\/)(\d+)$/);
  const bacnetSuggestedName=typeof objectNameEvidence==="string"&&objectNameEvidence.trim()
    ?objectNameEvidence.trim()
    :"BACnet Device "+String(deviceInstanceMatch?.[1]||"");
  const suggestedName=node.discovery_protocol==="bacnet"
    ?bacnetSuggestedName:node.display_name;
  const nameLabel=document.createElement("label");
  nameLabel.textContent="Station Device Name";
  const nameInput=document.createElement("input");
  nameInput.type="text";
  nameInput.maxLength=256;
  nameInput.required=true;
  nameInput.value=suggestedName;
  nameInput.setAttribute("aria-label","Station Device Name");
  nameLabel.append(nameInput);
  host.append(nameLabel);
  const button=document.createElement("button");
  button.type="button";
  button.className="secondary-button accept-discovery-action";
  button.textContent="Match / Add Device";
  button.addEventListener("click",async()=>{
    button.disabled=true;
    button.textContent="Добавление…";
    const transactionId=globalThis.crypto?.randomUUID
      ?globalThis.crypto.randomUUID()
      :("accept-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2));
    const deviceId=globalThis.crypto?.randomUUID
      ?"device-"+globalThis.crypto.randomUUID()
      :("device-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2));
    const deviceName=nameInput.value.trim();
    if(!deviceName||deviceName.length>256) {
      note.textContent="Укажите имя Station Device длиной от 1 до 256 символов.";
      button.textContent="Match / Add Device";
      button.disabled=false;
      return;
    }
    try {
      const result=await postJson(
        "/api/v1/projects/"+encodeURIComponent(context.projectId)
          +"/applications/"+encodeURIComponent(context.appId)
          +"/stations/"+encodeURIComponent(context.stationId)
          +"/networks/"+encodeURIComponent(context.networkId)
          +"/drivers/"+encodeURIComponent(context.driverId)
          +"/discovery/"+encodeURIComponent(observationId)+"/accept",
        {
          transaction_id:transactionId,
          device_id:deviceId,
          device_name:deviceName,
          expected_generation:context.generation,
          expected_application_revision:context.applicationRevision,
          expected_document_revision:context.documentRevision,
          expected_station_revision:context.stationRevision
        }
      );
      if(result.accepted!==true || result.identity_verified!==false) {
        throw new Error("Rust API не подтвердил ожидаемый результат Match/Add");
      }
      state.discoveryContexts.delete(observationId);
      await openProject(context.projectId);
      await revealDriverDevice(context.projectId,context.appId,context.stationId,context.networkId,context.driverId);
      setStatus("Device добавлен в каноническую Station-модель · Identity not verified",true);
    } catch(error) {
      if(!isAbortError(error)) {
        note.textContent=error.status===409
          ?"Конфигурация изменилась после Discovery. Обновите драйвер и выполните сканирование повторно."
          :"Не удалось добавить устройство: "+error.message;
        button.textContent="Повторить Match / Add";
        button.disabled=false;
      }
    }
  });
  host.append(button);
}
async function revealDriverDevice(projectId,appId,stationId,networkId,driverId) {
  const applicationNode="application/"+appId;
  const stationNode=applicationNode+"/station/"+stationId;
  const networksNode=stationNode+"/networks";
  const networkNode=networksNode+"/network/"+networkId;
  const driverNode=networkNode+"/driver/"+driverId;
  await expandTreeNode("project/"+projectId+"/applications");
  await expandTreeNode(applicationNode);
  await expandTreeNode(stationNode);
  await expandTreeNode(networksNode);
  await expandTreeNode(networkNode);
  await expandTreeNode(driverNode);
}
async function loadDriverInterface(node,host,note) {
  const projectId = state.projectId;
  const viewEpoch = state.viewEpoch;
  const match=node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/);
  if(!match) { note.textContent="Не удалось разобрать канонический Driver identity."; return; }
  const appId=match[1], stationId=match[2], networkId=match[3], driverId=match[4];
  const url="/api/v1/projects/"+encodeURIComponent(projectId)+"/applications/"+encodeURIComponent(appId)+"/stations/"+encodeURIComponent(stationId)+"/networks/"+encodeURIComponent(networkId)+"/drivers/"+encodeURIComponent(driverId);
  try {
    const detail=await getJson(url);
    if(!isCurrentView(viewEpoch) || state.projectId!==projectId || state.selected?.node_id!==node.node_id || !host.isConnected) return;
    note.remove();
    const table=document.createElement("table"); table.className="driver-detail-table";
    const body=document.createElement("tbody");
    const addRow=(key,value)=>{const row=document.createElement("tr");const th=document.createElement("th");th.textContent=key;const td=document.createElement("td");td.textContent=value===undefined||value===null||value===""?"—":String(value);row.append(th,td);body.append(row);};
    addRow("Network",detail.network_name);
    addRow("Network ID",detail.network_id);
    addRow("Network revision",detail.network_revision);
    addRow("Application revision",detail.application_revision);
    addRow("Station revision",detail.station_revision);
    addRow("Protocol",detail.manifest?.protocol);
    addRow("Driver ID",detail.driver.id);
    addRow("Manifest",detail.driver.manifest_id);
    addRow("Manifest version",detail.driver.manifest_version);
    addRow("Driver revision",detail.driver.revision);
    addRow("Network type",detail.network_kind);
    const transport=detail.driver.transport||{};
    addRow("Transport",transport.kind);
    if(transport.kind==="ip") addRow("Endpoint",transport.host+":"+transport.port);
    else if(transport.kind==="serial") {addRow("Serial port",transport.port_name);addRow("Baud rate",transport.baud_rate);}
    addRow("Supported transports",(detail.manifest?.supported_transports||[]).join(", "));
    table.append(body);host.append(table);

    const protocol=detail.manifest?.protocol;
    const canDiscover=(protocol==="bacnet" && transport.kind==="ip")
      || (protocol==="modbus" && (transport.kind==="ip" || transport.kind==="serial"));
    if(canDiscover) {
      const discoveryButton=document.createElement("button");
      discoveryButton.type="button";
      discoveryButton.className="discovery-action";
      const t=workbenchI18n[workbenchLanguage];
      discoveryButton.textContent=t.discoverDevices;
      const discoveryHint=document.createElement("p");
      discoveryHint.className="discovery-hint";
      discoveryHint.textContent=protocol==="bacnet"?t.discoverBacnetHint:t.discoverModbusHint;
      discoveryButton.addEventListener("click",async()=>{
        discoveryButton.disabled=true;
        discoveryButton.textContent=t.discoverRunning;
        try {
          const probe=protocol==="bacnet"
            ?{low_device_instance:0,high_device_instance:4194303,timeout_ms:10000,max_devices:128}
            :{protocol:transport.kind==="serial"?"modbus-rtu":"modbus-tcp",function:3,address:0,count:2};
          const transactionId=globalThis.crypto?.randomUUID
            ?globalThis.crypto.randomUUID()
            :("discovery-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2));
          const result=await postJson(
            "/api/v1/projects/"+encodeURIComponent(projectId)+"/applications/"+encodeURIComponent(appId)+"/stations/"+encodeURIComponent(stationId)+"/drivers/"+encodeURIComponent(driverId)+"/discovery/inbox",
            {transaction_id:transactionId,probe}
          );
          if(!isCurrentView(viewEpoch) || state.projectId!==projectId) return;
          if(result.accepted>0) {
            for(const observationId of result.observation_ids||[]) {
              state.discoveryContexts.set(observationId,{
                projectId,appId,stationId,networkId,driverId,
                generation:result.generation,
                applicationRevision:result.application_revision,
                documentRevision:result.document_revision,
                stationRevision:result.station_revision
              });
            }
            await openProject(projectId);
            await revealDiscoveryInbox(projectId,appId,stationId);
            setStatus(t.discoverSuccess.replace("{count}",String(result.accepted)),true);
          } else {
            discoveryHint.textContent=t.discoverNoResponse;
            discoveryButton.textContent=t.retryDiscovery;
            setStatus(t.discoverNoCandidates,true);
          }
        } catch(error) {
          if(!isAbortError(error) && isCurrentView(viewEpoch) && state.projectId===projectId) {
            discoveryHint.textContent=error.status===403
              ?t.discoverForbidden
              :t.discoverFailed.replace("{error}",error.message);
            discoveryButton.textContent=t.retryDiscovery;
            setStatus(t.discoverFailed.replace("{error}",error.message),true);
          }
        } finally {
          discoveryButton.disabled=false;
        }
      });
      host.append(discoveryButton,discoveryHint);
    }

    const devicesTitle=document.createElement("h3");devicesTitle.className="section-title";devicesTitle.textContent="Devices · "+(detail.driver.devices?.length||0);host.append(devicesTitle);
    const devices=document.createElement("table");devices.className="runtime-table";
    const head=document.createElement("thead");const tr=document.createElement("tr");
    for(const label of ["Device","Protocol address","Verified identity"]) {const th=document.createElement("th");th.textContent=label;tr.append(th);}
    head.append(tr);devices.append(head);
    const rows=document.createElement("tbody");
    for(const device of detail.driver.devices||[]) {
      const row=document.createElement("tr");const name=document.createElement("td");name.textContent=device.name;
      const address=document.createElement("td");address.textContent=device.protocol_address;
      const identity=document.createElement("td");const verified=device.verified_identity;
      identity.textContent=verified?[verified.manufacturer,verified.model,verified.confidence_basis_points===undefined?null:(verified.confidence_basis_points/100).toFixed(1)+"% confidence"].filter(Boolean).join(" · "):"Identity not verified";
      row.append(name,address,identity);rows.append(row);
    }
    devices.append(rows);host.append(devices);
    const pointsTitle=document.createElement("h3");pointsTitle.className="section-title";pointsTitle.textContent="Physical Points · "+(detail.points?.length||0);host.append(pointsTitle);
    const pointsTable=document.createElement("table");pointsTable.className="runtime-table";
    const pointsHead=document.createElement("thead");const pointsHeader=document.createElement("tr");
    for(const label of ["Point","Device","Direction","Access","Type / Unit","Quality semantics","Source binding"]) {const th=document.createElement("th");th.textContent=label;pointsHeader.append(th);}
    pointsHead.append(pointsHeader);pointsTable.append(pointsHead);
    const pointsBody=document.createElement("tbody");
    for(const point of detail.points||[]) {
      const row=document.createElement("tr");
      const cells=[point.name+" ("+point.id+")",point.owner?.device_id,point.direction,point.access,point.value_type?.scalar+" / "+point.value_type?.unit_code,point.quality_semantics,point.owner?.source_binding];
      for(const value of cells){const td=document.createElement("td");td.textContent=value===undefined||value===null?"—":String(value);row.append(td);}
      pointsBody.append(row);
    }
    pointsTable.append(pointsBody);host.append(pointsTable);
    const runtimeTitle=document.createElement("h3");runtimeTitle.className="section-title";runtimeTitle.textContent="Supervisor Runtime";host.append(runtimeTitle);
    const runtimePanel=document.createElement("div");runtimePanel.className="supervisor-runtime-unavailable";
    const runtimeState=document.createElement("strong");runtimeState.textContent="Получение состояния Supervisor…";
    const runtimeDetail=document.createElement("p");runtimeDetail.textContent="Данные запрашиваются у Rust Supervisor через защищённый Host Control.";
    runtimePanel.append(runtimeState,runtimeDetail);host.append(runtimePanel);
    try {
      const snapshot=await getJson("/api/v1/projects/"+encodeURIComponent(projectId)+"/applications/"+encodeURIComponent(appId)+"/stations/"+encodeURIComponent(stationId)+"/supervisor/workers");
      if(!isCurrentView(viewEpoch) || state.projectId!==projectId || state.selected?.node_id!==node.node_id || !host.isConnected) return;
      runtimePanel.className="supervisor-runtime-panel";
      runtimeState.textContent="Supervisor · "+snapshot.runtime_state;
      runtimeDetail.textContent=snapshot.runtime_state==="empty"?"В этой Station пока нет зарегистрированных Driver Instances.":"Состояние получено непосредственно от Rust Supervisor. Generation сверяется с Artifact Generation.";
      if(snapshot.workers?.length) {
        const workerTable=document.createElement("table");workerTable.className="runtime-table";
        const workerHead=document.createElement("thead");const workerHeader=document.createElement("tr");
        for(const label of ["Driver Instance","Worker / Protocol","Lifecycle","Process","PID","Artifact / Runtime Generation","Restarts","Last exit","Registry / Critical","Runtime session"]) {const th=document.createElement("th");th.textContent=label;workerHeader.append(th);}
        workerHead.append(workerHeader);workerTable.append(workerHead);
        const workerBody=document.createElement("tbody");
        for(const item of snapshot.workers) {
          const status=item.supervisor||{};const worker=status.worker||{};
          const row=document.createElement("tr");
          const generation=status.availability==="available"?String(item.artifact_generation)+" / "+String(worker.generation):String(item.artifact_generation)+" / —";
          const lifecycle=status.availability==="not_registered"?"not registered":(worker.lifecycle_state||"—");
          const process=status.availability==="not_registered"?"not registered":(worker.state||"—");
          const generationCell=status.generation_matches_artifact===false?generation+" · MISMATCH":generation;
          const lastExit=worker.last_exit_code===null||worker.last_exit_code===undefined?"—":String(worker.last_exit_code)+(worker.last_signal_termination?" · signal":"");
          const registration=(worker.registered===true?"registered":worker.registered===false?"unregistered":"—")+(worker.critical===true?" · critical":"");
          const values=[item.driver_instance_id||"—",(worker.driver_id||item.driver_id||"—")+" / "+(item.protocol||"—")+" · "+(item.worker_id||"—"),lifecycle,process,worker.pid??"—",generationCell,worker.restart_count??"—",lastExit,registration,item.runtime_session_attached===true?"attached":item.runtime_session_attached===false?"not attached":"—"];
          for(const value of values){const td=document.createElement("td");td.textContent=String(value);row.append(td);}
          workerBody.append(row);
        }
        workerTable.append(workerBody);host.append(workerTable);
      }
    } catch(supervisorError) {
      if(!isAbortError(supervisorError) && isCurrentView(viewEpoch) && state.projectId===projectId && state.selected?.node_id===node.node_id && host.isConnected) {
        runtimePanel.className="supervisor-runtime-unavailable";
        runtimeState.textContent=supervisorError.status===403?"Нет доступа к Supervisor Runtime":"Supervisor Runtime недоступен";
        runtimeDetail.textContent=supervisorError.status===503?"Host Control не зарегистрирован или Supervisor временно недоступен.":"Не удалось получить подтверждённое состояние: "+supervisorError.message;
      }
    }
  } catch(error) {
    if(!isAbortError(error) && isCurrentView(viewEpoch) && state.projectId===projectId && state.selected?.node_id===node.node_id && host.isConnected) note.textContent=error.status===403?"Нет разрешения engineering.driver.read для просмотра Driver Interface.":"Driver Interface API недоступен: "+error.message;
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
function refreshBacnetPointManagerRuntimeTable(node,snapshot) {
  const learned=state.bacnetPointLearnResults.get(node.node_id);
  const points=learned?.result?.worker?.result?.existing_points||[];
  const pointsById=new Map(points.map(point=>[point.point_id,point]));
  const runtimePoints=Array.isArray(snapshot?.points)?snapshot.points:[];
  const samples=new Map(runtimePoints.map(item=>[item.point_id,item.value]));
  const table=$("detail-content").querySelector(".bacnet-point-manager-grid table");
  if(!table) return;
  for(const row of table.querySelectorAll("tr[data-runtime-point-id]")) {
    const point=pointsById.get(row.dataset.runtimePointId);
    if(!point) continue;
    const projected=bacnetPointManagerWithPriorityArrayProbe(point,
      (bacnetPointManagerObjectIdentity(point)
        ?state.bacnetPriorityArrayResults.get(bacnetLearnBranchKey(node,
          bacnetPointManagerObjectIdentity(point)))?.result?.worker?.result
        :null));
    const cells=bacnetPointManagerRow(projected,samples.get(point.point_id)??null);
    for(const columnId of ["out","read_status","read_value"]) {
      const cell=row.querySelector('[data-column="'+columnId+'"]');
      if(cell) cell.textContent=String(cells[columnId]??"—");
    }
  }
}
async function refreshRuntime(silent = false) {
  const node=state.selected;
  const identity=selectedRuntimeIdentity(node);
  if(!identity)return;
  if(state.runtimeRefreshInFlight) {
    state.runtimeRefreshPending=true;
    return;
  }
  state.runtimeRefreshInFlight=true;
  const epoch = state.viewEpoch;
  const projectId = state.projectId;
  const {appId,stationId}=identity;
  if(!silent)setStatus("Чтение Runtime snapshot…");
  try {
    const snapshot=await getJson(`/api/v1/projects/${encodeURIComponent(projectId)}/applications/${encodeURIComponent(appId)}/stations/${encodeURIComponent(stationId)}/runtime/points`);
    if (!isCurrentView(epoch) || state.projectId!==projectId || state.selected?.node_id!==node.node_id) return;
    applyBacnetRuntimeSnapshot({appId,stationId},snapshot);
    if(node.kind==="bacnet_manager") refreshBacnetPointManagerRuntimeTable(node,snapshot);
    else renderNodeDetails(node);
    if(!silent)setStatus(`Runtime snapshot получен · Generation ${snapshot.generation ?? "—"}`,true);
  } catch(error) { if (!isAbortError(error) && isCurrentView(epoch)) showError(error); }
  finally {
    state.runtimeRefreshInFlight=false;
    if(state.runtimeRefreshPending) {
      state.runtimeRefreshPending=false;
      if(selectedRuntimeIdentity(state.selected)) queueMicrotask(()=>void refreshRuntime(true));
    }
  }
}
function showError(error) {
  const status=error.status? `HTTP ${error.status}`: "ошибка соединения";
  setStatus(`${status}: ${error.message}`,false);
  const host=$("detail-content");const note=document.createElement("p");note.className="notice error";note.textContent=`${status}. Проверьте сессию, права доступа и доступность Rust Engineering API.`;host.prepend(note);
}
async function runTreeSearch(query) {
  const value=query.trim(); if(!value) { if(state.searchActive) openProject(state.projectId); return; }
  if(!state.projectId) return;
  const epoch = beginViewTransition();
  state.selected=null; state.runtimeByStation.clear(); state.nodes.clear(); state.expanded.clear();
  $("tree-root").replaceChildren(); $("detail-title").textContent="Property Sheet"; $("detail-subtitle").textContent="Результаты поиска"; $("detail-content").replaceChildren(); $("inspector-content").replaceChildren();
  setStatus("Поиск объектов в Rust Engineering Tree…");
  try {
    const q=new URLSearchParams({q:value,limit:"100"});
    const results=await getJson(`/api/v1/projects/${encodeURIComponent(state.projectId)}/tree/search?${q}`);
    if (!isCurrentView(epoch)) return;
    state.searchActive=true; $("tree-root").replaceChildren(); state.nodes.clear();
    for(const node of results) createNodeRow(node,$("tree-root"));
    setStatus(`Найдено объектов: ${results.length}`,true);
    $("current-path").textContent=`Search: ${value}`;
  } catch(error) { if (!isAbortError(error) && isCurrentView(epoch)) showError(error); }
}
async function openProject(projectId) {
  const epoch = beginViewTransition();
  state.projectId=projectId.trim();state.selected=null;state.searchActive=false;state.runtimeByStation.clear();state.nodes.clear();state.expanded.clear();
  $("project-id").value=state.projectId;
  $("tree-root").replaceChildren();$("detail-title").textContent="Property Sheet";$("detail-subtitle").textContent=state.projectId?"Project: "+state.projectId:"Выберите Project";$("current-path").textContent=state.projectId;$("detail-content").replaceChildren();$("inspector-content").replaceChildren();$("quick-search").disabled=true;
  if(!state.projectId){setStatus("Введите Project ID для подключения к Rust API");return;}
  setStatus("Загрузка конфигурационного дерева…");
  try {
    const page=await getJson(makeTreeUrl(`project/${state.projectId}`));
    if (!isCurrentView(epoch)) return;
    for(const node of page.nodes)createNodeRow(node,$("tree-root"));
    $("quick-search").disabled=false;
    setStatus(`Project ${state.projectId} · ${page.total} корневых узлов`,true);
  } catch(error) { if (!isAbortError(error) && isCurrentView(epoch)) showError(error); }
}
$("login-form").addEventListener("submit",async event=>{
  event.preventDefault();
  const button=$("login-form").querySelector("button[type=submit]");
  const username=$("login-username").value.trim();
  const password=$("login-password").value;
  $("login-error").textContent="";
  button.disabled=true;
  try {
    const response=await fetch("/api/v1/auth/login",{
      method:"POST",
      credentials:"same-origin",
      headers:{ "Accept":"application/json", "Content-Type":"application/json" },
      cache:"no-store",
      body:JSON.stringify({username,password})
    });
    if(!response.ok) throw new Error(response.status===401?"Неверное имя пользователя или пароль.":`HTTP ${response.status}`);
    const session=await response.json();
    if(session.token_type!=="Bearer" || typeof session.access_token!=="string" || !session.access_token) {
      throw new Error("Сервер вернул некорректную сессию.");
    }
    state.accessToken=session.access_token;
    $("login-password").value="";
    $("login-form").hidden=true;
    $("project-form").hidden=false;
    $("logout-button").hidden=false;
    setStatus("Вход выполнен. Введите Project ID.",true);
    if($("project-id").value.trim()) await openProject($("project-id").value);
  } catch(error) {
    $("login-error").textContent=error.message||"Не удалось войти.";
    setStatus("Ошибка входа",false);
  } finally { button.disabled=false; }
});
$("logout-button").addEventListener("click",async()=>{
  const token=state.accessToken;
  if(!token) { requireLogin("Сессия завершена."); return; }
  const button=$("logout-button");
  button.disabled=true;
  try {
    const response=await fetch("/api/v1/auth/logout",{
      method:"POST",
      credentials:"same-origin",
      headers:authorizationHeaders(),
      cache:"no-store"
    });
    if(!response.ok && response.status!==401) throw new Error(`HTTP ${response.status}`);
    requireLogin("Сессия завершена. Для продолжения войдите снова.");
  } catch(error) {
    setStatus(`Не удалось подтвердить выход: ${error.message}`,false);
  } finally { button.disabled=false; }
});
$("project-form").addEventListener("submit",event=>{event.preventDefault();openProject($("project-id").value);});
$("reload-tree").addEventListener("click",()=>openProject(state.projectId));
$("refresh-runtime").addEventListener("click",()=>refreshRuntime());
$("toggle-nav-dock").addEventListener("click",()=>{
  const collapsed=document.querySelector(".workbench").classList.toggle("nav-collapsed");
  $("toggle-nav-dock").textContent=collapsed?"›":"‹";
  $("toggle-nav-dock").setAttribute("aria-expanded",String(!collapsed));
  $("toggle-nav-dock").title=collapsed?"Развернуть панель":"Свернуть панель";
});
const bottomMessages={
  console:"AVIC Engineering Workbench · Rust Engineering API · сообщения интерфейса и запросов",
  validation:"Validation API пока не подключён. Ошибки конфигурации не имитируются и не скрываются.",
  events:"Event service пока не подключён. Здесь появится журнал событий Station Runtime.",
  jobs:"Job service пока не подключён. Здесь появятся задачи discovery, deployment и обслуживания."
};
document.querySelectorAll(".bottom-tab").forEach(tab=>tab.addEventListener("click",()=>{
  document.querySelectorAll(".bottom-tab").forEach(item=>item.classList.toggle("active",item===tab));
  $("console-content").textContent=bottomMessages[tab.dataset.bottom]||bottomMessages.console;
}));
$("quick-search").addEventListener("keydown",event=>{ if(event.key==="Enter"){event.preventDefault();runTreeSearch(event.currentTarget.value);} if(event.key==="Escape"){event.currentTarget.value="";openProject(state.projectId);} });
document.addEventListener("pointerdown",event=>{if(!event.target.closest("#tree-context-menu")&&!event.target.closest(".tree-row-menu"))hideContextMenu();});
document.addEventListener("keydown",event=>{if(event.key==="Escape")hideContextMenu();});

document.querySelectorAll(".dock-tab").forEach(tab=>tab.addEventListener("click",()=>{
  document.querySelectorAll(".dock-tab").forEach(item=>item.classList.toggle("active",item===tab));
  const palette=tab.dataset.dock==="palette";
  $("nav-dock-content").hidden=palette;
  $("palette-dock-content").hidden=!palette;
}));
$("close-view").addEventListener("click",()=>{
  stopRuntimeAutoRefresh();
  state.selected=null;
  state.selectionEpoch += 1;
  document.querySelectorAll(".tree-row.selected").forEach(el=>el.classList.remove("selected"));
  $("detail-title").textContent="Property Sheet";
  $("detail-subtitle").textContent="Выберите объект в Nav";
  $("detail-content").innerHTML='<div class="empty-state"><span class="empty-icon">⌖</span><strong>Рабочая область пуста</strong><p>Выберите объект в навигационном дереве, чтобы открыть его Property Sheet.</p></div>';
  $("inspector-content").innerHTML='<div class="empty-state compact"><strong>Нет выбранного объекта</strong><p>Сведения об объекте и его конфигурации.</p></div>';
  $("refresh-runtime").disabled=true;
});
const params=new URLSearchParams(location.search);const initial=params.get("project");
if(initial) $("project-id").value=initial;
requireLogin("Войдите в Engineering Host для продолжения.");

/* Workbench shell: persistent RU/EN preference and accessible resizable docks. */
const workbenchI18n = {
  ru: {
    menus:["Файл","Правка","Поиск","Закладки","Инструменты","Окно","Справка"],
    nav:"Навигация", palette:"Палитра", myNetwork:"Моя сеть", projectId:"ID проекта", open:"Открыть",
    inspector:"Инспектор", properties:"Свойства", propertySheet:"Панель свойств", chooseObject:"Выберите объект в навигации",
    refreshRuntime:"Обновить Runtime", bottom:["Консоль","Проверка","События","Задачи"],
    search:"Поиск объектов…", emptyTitle:"Рабочая область пуста", emptyBody:"Выберите объект в дереве навигации, чтобы открыть его свойства.",
    noSelection:"Объект не выбран", inspectorHint:"Сведения об объекте и его конфигурации.",
    language:"EN", navResize:"Изменить ширину дерева", inspectorResize:"Изменить ширину инспектора", bottomResize:"Изменить высоту нижней панели",
    discoverDevices:"Обнаружить устройства · только чтение", discoverRunning:"Идёт обнаружение…", retryDiscovery:"Повторить обнаружение",
    discoverBacnetHint:"BACnet/IP Who-Is/I-Am. Кандидаты появятся в Discovery Inbox; конфигурация станции не изменяется.",
    discoverModbusHint:"Проба Modbus только на чтение: FC03, адрес 0, 2 регистра, основной Unit ID драйвера. Записи в устройство нет.",
    discoverNoResponse:"Ответов нет. Проверьте интерфейс, endpoint, Unit ID и диапазон адресов.",
    discoverNoCandidates:"Обнаружение завершено: кандидаты не найдены.",
    discoverSuccess:"Обнаружение завершено: {count} кандидатов добавлено в Discovery Inbox.",
    discoverForbidden:"Недостаточно прав: требуется engineering.driver.configure.",
    discoverFailed:"Не удалось выполнить Discovery: {error}"
  },
  en: {
    menus:["File","Edit","Search","Bookmarks","Tools","Window","Help"],
    nav:"Nav", palette:"Palette", myNetwork:"My Network", projectId:"Project ID", open:"Open",
    inspector:"Inspector", properties:"Properties", propertySheet:"Property Sheet", chooseObject:"Select an object in Nav",
    refreshRuntime:"Refresh Runtime", bottom:["Console","Validation","Events","Jobs"],
    search:"Search objects…", emptyTitle:"Workspace is empty", emptyBody:"Select an object in the navigation tree to open its Property Sheet.",
    noSelection:"No object selected", inspectorHint:"Object details and configuration.",
    language:"RU", navResize:"Resize navigation tree", inspectorResize:"Resize inspector", bottomResize:"Resize bottom panel",
    discoverDevices:"Discover devices · read only", discoverRunning:"Discovery running…", retryDiscovery:"Retry Discovery",
    discoverBacnetHint:"BACnet/IP Who-Is/I-Am. Candidates appear in Discovery Inbox; Station configuration is unchanged.",
    discoverModbusHint:"Read-only Modbus probe: FC03, address 0, 2 registers, the driver's configured primary Unit ID. No device writes are performed.",
    discoverNoResponse:"No response. Check the interface, endpoint, Unit ID, and address range.",
    discoverNoCandidates:"Discovery completed: no candidates found.",
    discoverSuccess:"Discovery completed: {count} candidate(s) added to Discovery Inbox.",
    discoverForbidden:"Permission denied: engineering.driver.configure is required.",
    discoverFailed:"Discovery failed: {error}"
  }
};
let workbenchLanguage = localStorage.getItem("avic-workbench-language") === "en" ? "en" : "ru";
function applyWorkbenchLanguage(language) {
  workbenchLanguage = language === "en" ? "en" : "ru";
  localStorage.setItem("avic-workbench-language", workbenchLanguage);
  const t = workbenchI18n[workbenchLanguage];
  document.documentElement.lang = workbenchLanguage;
  document.querySelectorAll(".menubar .menu-label").forEach((node,index)=>{ if(t.menus[index]) node.textContent=t.menus[index]; });
  const setText=(id,value)=>{const node=$(id);if(node)node.textContent=value;};
  setText("language-toggle",t.language);
  setText("detail-title",t.propertySheet);
  setText("detail-subtitle",t.chooseObject);
  setText("refresh-runtime",t.refreshRuntime);
  const dockTabs=document.querySelectorAll(".dock-tab");
  if(dockTabs[0])dockTabs[0].textContent=t.nav;
  if(dockTabs[1])dockTabs[1].textContent=t.palette;
  const headings=document.querySelectorAll(".nav-dock .dock-heading strong");
  if(headings[0])headings[0].textContent=t.myNetwork;
  const inspectorHeading=document.querySelector(".inspector-dock .dock-heading strong");
  if(inspectorHeading)inspectorHeading.textContent=t.inspector;
  const inspectorMeta=document.querySelector(".inspector-dock .dock-heading span");
  if(inspectorMeta)inspectorMeta.textContent=t.properties;
  const projectLabel=document.querySelector('label[for="project-id"]');
  if(projectLabel)projectLabel.textContent=t.projectId;
  const openButton=document.querySelector("#project-form button[type=submit]");
  if(openButton)openButton.textContent=t.open;
  const search=$("quick-search");if(search)search.placeholder=t.search;
  document.querySelectorAll(".bottom-tab").forEach((tab,index)=>{if(t.bottom[index])tab.textContent=t.bottom[index];});
  const emptyTitle=document.querySelector("#detail-content .empty-state strong");
  if(emptyTitle)emptyTitle.textContent=t.emptyTitle;
  const emptyBody=document.querySelector("#detail-content .empty-state p");
  if(emptyBody)emptyBody.textContent=t.emptyBody;
  const inspectorEmpty=document.querySelector("#inspector-content .empty-state strong");
  if(inspectorEmpty)inspectorEmpty.textContent=t.noSelection;
  const inspectorHint=document.querySelector("#inspector-content .empty-state p");
  if(inspectorHint)inspectorHint.textContent=t.inspectorHint;
  const navHandle=$("nav-resize-handle");if(navHandle)navHandle.setAttribute("aria-label",t.navResize);
  const inspectorHandle=$("inspector-resize-handle");if(inspectorHandle)inspectorHandle.setAttribute("aria-label",t.inspectorResize);
  const bottomHandle=$("bottom-resize-handle");if(bottomHandle)bottomHandle.setAttribute("aria-label",t.bottomResize);
}
$("language-toggle")?.addEventListener("click",()=>applyWorkbenchLanguage(workbenchLanguage==="ru"?"en":"ru"));

function installWorkbenchSplitter(id, axis, cssVariable, min, max, direction) {
  const handle=$(id);if(!handle)return;
  const readValue=()=>Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue(cssVariable))||min;
  const apply=(value)=>document.documentElement.style.setProperty(cssVariable,String(Math.max(min,Math.min(max,value)))+"px");
  let start=0, initial=0, activePointer=null;
  handle.addEventListener("pointerdown",event=>{
    if(event.button!==0 || window.matchMedia("(max-width: 620px)").matches)return;
    event.preventDefault();
    activePointer=event.pointerId;start=axis==="x"?event.clientX:event.clientY;initial=readValue();
    handle.classList.add("dragging");document.body.classList.add(axis==="x"?"is-resizing":"is-resizing-y");
    handle.setPointerCapture(event.pointerId);
  });
  handle.addEventListener("pointermove",event=>{
    if(activePointer!==event.pointerId)return;
    const current=axis==="x"?event.clientX:event.clientY;
    const delta=axis==="x"?(current-start)*direction:(start-current);
    apply(initial+delta);
  });
  const finish=event=>{
    if(activePointer!==event.pointerId)return;
    activePointer=null;handle.classList.remove("dragging");document.body.classList.remove("is-resizing","is-resizing-y");
  };
  handle.addEventListener("pointerup",finish);handle.addEventListener("pointercancel",finish);
  handle.addEventListener("keydown",event=>{
    if(!["ArrowLeft","ArrowRight","ArrowUp","ArrowDown"].includes(event.key))return;
    event.preventDefault();
    const step=event.shiftKey?32:8;
    let delta=0;
    if(axis==="x")delta=event.key==="ArrowLeft"?-step:event.key==="ArrowRight"?step:0;
    else delta=event.key==="ArrowUp"?step:event.key==="ArrowDown"?-step:0;
    apply(readValue()+delta*direction);
  });
}
installWorkbenchSplitter("nav-resize-handle","x","--nav-width",180,520,1);
installWorkbenchSplitter("inspector-resize-handle","x","--inspector-width",190,520,-1);
installWorkbenchSplitter("bottom-resize-handle","y","--bottom-height",72,320,1);
applyWorkbenchLanguage(workbenchLanguage);
