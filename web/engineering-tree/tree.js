import { workbenchI18n, getWorkbenchLanguage } from "./shell.js";
import { iconFor, labelFor, nodePath, stationKey } from "./tree-model.js";
import { createEngineeringTreeApi } from "./tree-api.js";
import { renderInspector } from "./inspector.js";
import { createPropertySheetRenderer } from "./property-sheet.js";
import { createTreeContextMenu } from "./tree-interactions.js";
import { createTreeNodeRow, updateTreeNodeLive } from "./tree-renderer.js";

const $ = (id) => document.getElementById(id);
const state = { projectId: "", selected: null, runtimeByStation: new Map(), discoveryContexts: new Map(), expanded: new Set(), nodes: new Map(), searchActive: false, viewEpoch: 0, selectionEpoch: 0, activeController: null, loadingNodes: new Map() };
const api = createEngineeringTreeApi({
  getSignal: () => state.activeController?.signal,
  getProjectId: () => state.projectId
});
const { getJson, postJson, makeTreeUrl } = api;
const createNodeRow = (node, depthContainer) => createTreeNodeRow(node, depthContainer, {
  state,
  showContextMenu,
  selectNode,
  toggleNode,
  updateNodeLive: (item, element) => updateTreeNodeLive(item, element, state)
});
const propertySheet = createPropertySheetRenderer({
  state,
  getElement: $,
  iconFor,
  labelFor,
  stationKey,
  loadDriverInterface,
  renderDiscoveryObservation
});
const treeContextMenu = createTreeContextMenu({
  getElement: $,
  state,
  nodePath,
  selectNode,
  toggleNode,
  setStatus,
  discoverDriver
});
const { hideContextMenu, showContextMenu } = treeContextMenu;
function beginViewTransition() {
  state.activeController?.abort();
  state.activeController = new AbortController();
  state.viewEpoch += 1;
  state.selectionEpoch += 1;
  return state.viewEpoch;
}
function isCurrentView(epoch) { return epoch === state.viewEpoch; }
function isAbortError(error) { return error?.name === "AbortError"; }
function setStatus(message, connected = null) {
  $("status-message").textContent = message;
  if (connected !== null) {
    $("connection-state").textContent = connected ? "Rust API подключён" : "Нет соединения";
    $("connection-state").classList.toggle("connected", connected);
  }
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
  if (!children.hidden) {
    children.hidden = true;
    row.setAttribute("aria-expanded", "false");
    twisty.setAttribute("aria-expanded", "false");
    twisty.setAttribute("aria-label", `Expand ${node.display_name}`);
    twisty.textContent = "▸";
    state.expanded.delete(node.node_id);
    return;
  }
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
  children.hidden = false;
  row.setAttribute("aria-expanded", "true");
  twisty.setAttribute("aria-expanded", "true");
  twisty.setAttribute("aria-label", `Collapse ${node.display_name}`);
  twisty.textContent = "▾";
  state.expanded.add(node.node_id);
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
function selectNode(node,row) {
  const selectionEpoch = ++state.selectionEpoch;
  const projectId = state.projectId;
  document.querySelectorAll(".tree-row.selected").forEach(el=>el.classList.remove("selected"));
  row.classList.add("selected");
  state.selected=node;
  const selectionEvent = new CustomEvent("avic:node-selected",{detail:{node},cancelable:true});
  const selectionHandled = !document.dispatchEvent(selectionEvent);
  if (!selectionHandled) document.dispatchEvent(new CustomEvent("avic:activate-property-sheet"));
  $("detail-title").textContent=node.display_name;
  $("detail-subtitle").textContent=labelFor(node.kind);
  $("current-path").textContent=nodePath(node,state.nodes);
  $("refresh-runtime").disabled=node.kind!=="station";
  if (!selectionHandled) propertySheet.renderNodeDetails(node);
  renderInspector($("inspector-content"),node,{
    onDiscover: async () => {
      try {
        await discoverDriver(node);
      } catch (error) {
        setStatus("Ошибка Discovery: " + error.message);
        throw error;
      }
    }
  });
  if (node.kind === "point") void refreshRuntimeForPoint(node, selectionEpoch, projectId, !selectionHandled);
  if (node.kind === "station") void refreshRuntime();
  getJson(`/api/v1/projects/${encodeURIComponent(projectId)}/tree/breadcrumbs?node_id=${encodeURIComponent(node.node_id)}`).then(path=>{
    if(state.projectId===projectId && state.selectionEpoch===selectionEpoch && state.selected?.node_id===node.node_id){
      $("current-path").textContent=path.map(item=>item.display_name).join(" / ");
      document.dispatchEvent(new CustomEvent("avic:node-breadcrumbs",{detail:{nodeId:node.node_id,path}}));
    }
  }).catch(()=>{});
}

async function refreshRuntimeForPoint(node, selectionEpoch, projectId, renderPropertySheet) {
  const match = node.node_id.match(/^point\/([^/]+)\/([^/]+)\/(.+)$/);
  if (!match) return;
  const [, appId, stationId] = match;
  const key = `${appId}::${stationId}`;
  if (state.runtimeByStation.has(key)) return;
  const epoch = state.viewEpoch;
  try {
    const snapshot = await getJson(
      `/api/v1/projects/${encodeURIComponent(projectId)}/applications/${encodeURIComponent(appId)}/stations/${encodeURIComponent(stationId)}/runtime/points`
    );
    if (!isCurrentView(epoch)
      || state.projectId !== projectId
      || state.selectionEpoch !== selectionEpoch
      || state.selected?.node_id !== node.node_id) return;
    state.runtimeByStation.set(key, snapshot);
    document.querySelectorAll(".tree-row").forEach(row => {
      const item = state.nodes.get(row.dataset.nodeId);
      const live = row.querySelector(".node-live");
      if (item && live) updateTreeNodeLive(item, live, state);
    });
    if (renderPropertySheet) propertySheet.renderNodeDetails(node);
    setStatus(`Runtime snapshot получен · Generation ${snapshot.generation ?? "—"}`, true);
  } catch (error) {
    if (!isAbortError(error)
      && isCurrentView(epoch)
      && state.projectId === projectId
      && state.selectionEpoch === selectionEpoch
      && state.selected?.node_id === node.node_id) showError(error);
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
  const note=document.createElement("p");
  note.className="notice";
  note.textContent=context
    ?"Проверьте адрес и добавьте найденное устройство в выбранную Network/Driver. Идентичность останется непроверенной до отдельной процедуры подтверждения."
    :"Контекст сканирования этой сессии отсутствует. Повторите Discovery для соответствующего драйвера, чтобы получить свежие Generation и Revision.";
  host.append(note);
  if(!context || context.projectId!==state.projectId || context.appId!==appId || context.stationId!==stationId) return;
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
    const deviceName=node.display_name;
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
async function discoverDriver(node) {
  const match=node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)\/networks\/network\/([^/]+)\/driver\/([^/]+)$/);
  if(!match) throw new Error("Не удалось определить Network/Driver для Discovery.");
  const [,appId,stationId,networkId,driverId]=match;
  const projectId=state.projectId;
  const base="/api/v1/projects/"+encodeURIComponent(projectId)
    +"/applications/"+encodeURIComponent(appId)
    +"/stations/"+encodeURIComponent(stationId);
  const detail=await getJson(base+"/networks/"+encodeURIComponent(networkId)
    +"/drivers/"+encodeURIComponent(driverId));
  if(!Array.isArray(detail.manager_operations) || !detail.manager_operations.includes("discover")) {
    throw new Error("Rust Manager Registry не разрешает Discovery для этого драйвера.");
  }
  const protocol=detail.manifest?.protocol;
  const transport=detail.driver?.transport||{};
  const canDiscover=(protocol==="bacnet" && transport.kind==="ip")
    || (protocol==="modbus" && (transport.kind==="ip" || transport.kind==="serial"))
    || (protocol==="knx" && transport.kind==="ip");
  if(!canDiscover) throw new Error("Для этого профиля нет проверенного C-worker Discovery.");
  const probe=protocol==="bacnet"
    ?{low_device_instance:0,high_device_instance:4194303,timeout_ms:10000,max_devices:128}
    :protocol==="knx"
      ?{timeout_ms:10000}
      :{protocol:transport.kind==="serial"?"modbus-rtu":"modbus-tcp",function:3,address:0,count:2};
  const transactionId=globalThis.crypto?.randomUUID
    ?globalThis.crypto.randomUUID()
    :("discovery-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2));
  const result=await postJson(base+"/drivers/"+encodeURIComponent(driverId)+"/discovery/inbox",
    {transaction_id:transactionId,probe});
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
    setStatus("Discovery завершён: "+result.accepted+" наблюдений помещено во входящие.",true);
  } else {
    setStatus("Discovery завершён: новых устройств не найдено.",true);
  }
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
    const managerOperations=Array.isArray(detail.manager_operations)
      ?detail.manager_operations:[];
    addRow("Rust manager operations",managerOperations.join(", ")||"—");
    table.append(body);host.append(table);

    const protocol=detail.manifest?.protocol;
    const canDiscover=managerOperations.includes("discover")
      && ((protocol==="bacnet" && transport.kind==="ip")
        || (protocol==="modbus" && (transport.kind==="ip" || transport.kind==="serial"))
        || (protocol==="knx" && transport.kind==="ip"));
    if(canDiscover) {
      const discoveryButton=document.createElement("button");
      discoveryButton.type="button";
      discoveryButton.className="discovery-action";
      const t=workbenchI18n[getWorkbenchLanguage()];
      discoveryButton.textContent=t.discoverDevices;
      const discoveryHint=document.createElement("p");
      discoveryHint.className="discovery-hint";
      discoveryHint.textContent=protocol==="bacnet"?t.discoverBacnetHint:protocol==="knx"?"KNXnet/IP: поиск установок через Core Search.":t.discoverModbusHint;
      discoveryButton.addEventListener("click",async()=>{
        discoveryButton.disabled=true;
        discoveryButton.textContent=t.discoverRunning;
        try {
          const probe=protocol==="bacnet"
            ?{low_device_instance:0,high_device_instance:4194303,timeout_ms:10000,max_devices:128}
            :protocol==="knx"
              ?{timeout_ms:10000}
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
async function refreshRuntime() {
  const node=state.selected;if(!node||node.kind!=="station")return;
  const epoch = state.viewEpoch;
  const projectId = state.projectId;
  const match=node.node_id.match(/^application\/([^/]+)\/station\/([^/]+)$/);
  if(!match){setStatus("Не удалось определить Station identity");return;}
  const [,appId,stationId]=match;
  setStatus("Чтение Runtime snapshot…");
  try {
    const snapshot=await getJson(`/api/v1/projects/${encodeURIComponent(projectId)}/applications/${encodeURIComponent(appId)}/stations/${encodeURIComponent(stationId)}/runtime/points`);
    if (!isCurrentView(epoch) || state.projectId!==projectId || state.selected?.node_id!==node.node_id) return;
    state.runtimeByStation.set(`${appId}::${stationId}`,snapshot);
    document.querySelectorAll(".tree-row").forEach(row=>{const node=state.nodes.get(row.dataset.nodeId);if(node){const live=row.querySelector(".node-live");if(live)updateTreeNodeLive(node,live,state);}});
    propertySheet.renderNodeDetails(node);setStatus(`Runtime snapshot получен · Generation ${snapshot.generation ?? "—"}`,true);
  } catch(error) { if (!isAbortError(error) && isCurrentView(epoch)) showError(error); }
}
function showError(error) {
  const status=error.status? `HTTP ${error.status}`: "ошибка соединения";
  setStatus(`${status}: ${error.message}`,false);
  const host=$("detail-content");const note=document.createElement("p");note.className="notice error";note.textContent=`${status}. Проверьте сессию, права доступа и доступность Rust Engineering API.`;host.prepend(note);
}
document.addEventListener("avic:run-tree-search",event=>{
  const value=String(event.detail?.query||"").trim();
  if($("quick-search"))$("quick-search").value=value;
  if(!state.projectId){setStatus(document.documentElement.lang==="en"?"Open a Project before searching.":"Сначала откройте Project.");return;}
  runTreeSearch(value);
});
async function runTreeSearch(query) {
  const value=query.trim();
  if(!value) { document.dispatchEvent(new CustomEvent("avic:search-cleared")); if(state.searchActive) openProject(state.projectId); return; }
  if(!state.projectId) return;
  const epoch = beginViewTransition();
  document.dispatchEvent(new CustomEvent("avic:search-started",{detail:{query:value}}));
  state.selected=null; document.dispatchEvent(new CustomEvent("avic:node-selected",{detail:{node:null}})); state.runtimeByStation.clear(); state.nodes.clear(); state.expanded.clear();
  $("tree-root").replaceChildren(); $("inspector-content").replaceChildren();
  setStatus("Поиск объектов в Rust Engineering Tree…");
  try {
    const q=new URLSearchParams({q:value,limit:"100"});
    const results=await getJson(`/api/v1/projects/${encodeURIComponent(state.projectId)}/tree/search?${q}`);
    if (!isCurrentView(epoch)) return;
    state.searchActive=true; $("tree-root").replaceChildren(); state.nodes.clear();
    for(const node of results) createNodeRow(node,$("tree-root"));
    document.dispatchEvent(new CustomEvent("avic:search-results",{detail:{query:value,projectId:state.projectId,results}}));
    setStatus(`Найдено объектов: ${results.length}`,true);
    $("current-path").textContent=`Search: ${value}`;
  } catch(error) {
    if (!isAbortError(error) && isCurrentView(epoch)) {
      document.dispatchEvent(new CustomEvent("avic:search-error",{detail:{message:error.message,status:error.status||0}}));
      showError(error);
    }
  }
}
async function openProject(projectId) {
  const epoch = beginViewTransition();
  state.projectId=projectId.trim();state.selected=null;document.dispatchEvent(new CustomEvent("avic:node-selected",{detail:{node:null}}));document.dispatchEvent(new CustomEvent("avic:project-changed",{detail:{projectId:state.projectId}}));state.searchActive=false;state.runtimeByStation.clear();state.nodes.clear();state.expanded.clear();
  $("project-id").value=state.projectId;
  document.dispatchEvent(new CustomEvent("avic:search-cleared"));
  $("tree-root").replaceChildren();$("detail-title").textContent="Property Sheet";$("detail-subtitle").textContent=state.projectId?"Project: "+state.projectId:"Выберите Project";$("current-path").textContent=state.projectId;$("detail-content").replaceChildren();$("inspector-content").replaceChildren();$("quick-search").disabled=true;$("run-quick-search").disabled=true;
  if(!state.projectId){setStatus("Введите Project ID для подключения к Rust API");return;}
  setStatus("Загрузка конфигурационного дерева…");
  try {
    const page=await getJson(makeTreeUrl(`project/${state.projectId}`));
    if (!isCurrentView(epoch)) return;
    for(const node of page.nodes)createNodeRow(node,$("tree-root"));
    $("quick-search").disabled=false;$("run-quick-search").disabled=false;
    setStatus(`Project ${state.projectId} · ${page.total} корневых узлов`,true);
  } catch(error) { if (!isAbortError(error) && isCurrentView(epoch)) showError(error); }
}
$("project-form").addEventListener("submit",event=>{event.preventDefault();openProject($("project-id").value);});
$("reload-tree").addEventListener("click",()=>openProject(state.projectId));
$("refresh-runtime").addEventListener("click",refreshRuntime);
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
const quickSearch=$("quick-search");
const runQuickSearch=$("run-quick-search");
const clearQuickSearch=$("clear-quick-search");
function submitQuickSearch(){if(!quickSearch?.disabled)runTreeSearch(quickSearch.value);}
runQuickSearch?.addEventListener("click",submitQuickSearch);
clearQuickSearch?.addEventListener("click",()=>{
  if(quickSearch)quickSearch.value="";
  if(state.searchActive)openProject(state.projectId);
  else quickSearch?.focus();
});
quickSearch?.addEventListener("keydown",event=>{
  if(event.key==="Enter"){event.preventDefault();submitQuickSearch();}
  if(event.key==="Escape"){
    event.preventDefault();quickSearch.value="";
    if(state.searchActive)openProject(state.projectId);
    else quickSearch.blur();
  }
});
document.addEventListener("pointerdown",event=>{if(!event.target.closest("#tree-context-menu")&&!event.target.closest(".tree-row-menu"))hideContextMenu();});
document.addEventListener("keydown",event=>{if(event.key==="Escape")hideContextMenu();});

document.querySelectorAll(".dock-tab").forEach(tab=>tab.addEventListener("click",()=>{
  document.querySelectorAll(".dock-tab").forEach(item=>item.classList.toggle("active",item===tab));
  const palette=tab.dataset.dock==="palette";
  $("nav-dock-content").hidden=palette;
  $("palette-dock-content").hidden=!palette;
}));
$("close-view")?.addEventListener("click",()=>{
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
if(initial)openProject(initial);else setStatus("Введите Project ID для подключения к Rust API");

