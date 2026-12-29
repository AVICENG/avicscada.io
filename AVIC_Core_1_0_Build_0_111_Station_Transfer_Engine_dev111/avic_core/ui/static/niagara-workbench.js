const $=(s,r=document)=>r.querySelector(s);const $$=(s,r=document)=>[...r.querySelectorAll(s)];
const shell=$("#wbShell"),main=$("#wbMain"),consolePane=$("#consolePane"),consoleOut=$("#consoleOutput"),status=$("#statusMessage");
function log(message){const line=document.createElement("div");line.textContent=message;consoleOut.append(line);consoleOut.scrollTop=consoleOut.scrollHeight}
function setStatus(message){status.textContent=message}
function runCommand(command,args){if(window.NiagaraWorkbenchRuntime)return window.NiagaraWorkbenchRuntime.run(command,args);setStatus("Workbench runtime is starting");}
function togglePane(which){const el=$("#"+which+"Sidebar");const closed=el.classList.toggle("is-collapsed");main.classList.toggle(which+"-closed",closed);const both=$("#navigatorSidebar").classList.contains("is-collapsed")&&$("#paletteSidebar").classList.contains("is-collapsed");main.classList.toggle("both-sidebars-closed",both);setStatus((closed?"Closed ":"Opened ")+(which==="navigator"?"Navigator":"Palette"))}
$$("[data-pane-close]").forEach(b=>b.addEventListener("click",()=>togglePane(b.dataset.paneClose)));
let activePaneMenu=null;
function closePaneMenu(){activePaneMenu?.remove();activePaneMenu=null}
function showPaneMenu(button){
  closePaneMenu();
  const pane=button.dataset.paneMenu,menu=document.createElement("div");
  menu.className="wb-node-context wb-pane-popup";menu.setAttribute("role","menu");
  const actions=[
    {label:"Show Navigator",run:()=>{if($("#navigatorSidebar").classList.contains("is-collapsed"))togglePane("navigator")}},
    {label:"Show Palette",run:()=>{if($("#paletteSidebar").classList.contains("is-collapsed"))togglePane("palette")}},
    {label:"Hide "+(pane==="navigator"?"Navigator":"Palette"),run:()=>togglePane(pane)},
    {label:"Show / hide Console",run:()=>{$("[data-console-toggle]").click()}},
    {label:"Reset pane widths",run:()=>{document.documentElement.style.setProperty("--nav-width","264px");document.documentElement.style.setProperty("--palette-width","252px")}}
  ];
  for(const item of actions){const row=document.createElement("button");row.type="button";row.textContent=item.label;row.setAttribute("role","menuitem");row.addEventListener("click",()=>{closePaneMenu();item.run()});menu.append(row)}
  document.body.append(menu);const rect=button.getBoundingClientRect();menu.style.left=Math.max(4,Math.min(rect.right-menu.offsetWidth,innerWidth-menu.offsetWidth-4))+"px";menu.style.top=(rect.bottom+2)+"px";activePaneMenu=menu;
  setTimeout(()=>document.addEventListener("pointerdown",onPaneMenuOutside,{once:true}),0);
}
function onPaneMenuOutside(event){if(activePaneMenu&&!activePaneMenu.contains(event.target)){closePaneMenu()}else if(activePaneMenu){document.addEventListener("pointerdown",onPaneMenuOutside,{once:true})}}
$("[data-pane-menu]").forEach(b=>b.addEventListener("click",()=>showPaneMenu(b)));
$("[data-console-toggle]").addEventListener("click",()=>{consolePane.classList.toggle("is-collapsed");shell.classList.toggle("console-closed")});
$("[data-console-clear]").addEventListener("click",()=>{consoleOut.replaceChildren();setStatus("Console cleared")});
$("#paletteSearch").addEventListener("input",e=>{const q=e.target.value.trim();$("#paletteTree").dataset.query=q});
$("[data-command='palette-clear']").addEventListener("click",()=>{$("#paletteSearch").value="";$("#paletteSearch").dispatchEvent(new Event("input"))});
for(const splitter of $$("[data-splitter]")){let startX=0,startWidth=0;splitter.addEventListener("pointerdown",e=>{startX=e.clientX;const key=splitter.dataset.splitter;startWidth=parseInt(getComputedStyle(document.documentElement).getPropertyValue(key==="navigator"?"--nav-width":"--palette-width"));splitter.setPointerCapture(e.pointerId)});splitter.addEventListener("pointermove",e=>{if(!splitter.hasPointerCapture(e.pointerId))return;const key=splitter.dataset.splitter;const variable=key==="navigator"?"--nav-width":"--palette-width";document.documentElement.style.setProperty(variable,Math.max(150,Math.min(520,startWidth+e.clientX-startX))+"px")});splitter.addEventListener("pointerup",e=>{if(splitter.hasPointerCapture(e.pointerId))splitter.releasePointerCapture(e.pointerId)})}
const clock=$("#workbenchClock");if(clock){const updateClock=()=>{clock.textContent=new Intl.DateTimeFormat(undefined,{hour:"2-digit",minute:"2-digit"}).format(new Date())};updateClock();setInterval(updateClock,30000)}
log("Niagara Workbench HTML shell initialized. Station-backed commands remain disabled until registered.");
window.NiagaraWorkbench={log,setStatus,registerCommand(id,handler){return window.NiagaraWorkbenchRuntime?.registerCommand(id,handler)},runCommand(id,args){return window.NiagaraWorkbenchRuntime?.run(id,args)},openView(view){if(window.NiagaraWorkbenchRuntime){return window.NiagaraWorkbenchRuntime.upsertTab({id:view.id||"view-"+Date.now(),title:view.title||view.id||"View",ord:view.ord||"",viewType:view.viewType||"unknown",element:view.element,render:view.render,session:view.session,capabilities:view.capabilities||[],dirty:!!view.dirty})}const tabs=$("#workspaceTabs");tabs.querySelector(".wb-tabs-empty")?.remove();const tab=document.createElement("button");tab.type="button";tab.className="wb-view-tab";tab.textContent=view.title;tab.setAttribute("role","tab");tabs.append(tab);if(view.element)$("#workspaceView").replaceChildren(view.element)},setNavigatorModel(model){window.dispatchEvent(new CustomEvent("niagara:navigator-model",{detail:model}))},setPaletteModel(model){window.dispatchEvent(new CustomEvent("niagara:palette-model",{detail:model}))},setTreeApi(api){window.NiagaraWorkbenchTrees?.setApi(api)}};

import('./niagara-shell-runtime.js').then(({createShellRuntime})=>{createShellRuntime({log,setStatus});log('Niagara shell session runtime loaded.');}).catch(error=>{log('Shell runtime load failed: '+error.message);setStatus('Workbench runtime unavailable')});
import('./niagara-tree-model.js').then(({createNiagaraTrees})=>{createNiagaraTrees();window.NiagaraWorkbenchRuntime?.refreshCommandUi();log('Niagara Navigator and Palette adapters loaded; waiting for canonical typed models.');}).catch(error=>{log('Tree adapter load failed: '+error.message);setStatus('Navigator/Palette adapter unavailable')});
import('./niagara-workbench-views.js').then(module=>{let stationRequest=null;const request=(operation,payload)=>stationRequest?stationRequest(operation,payload):Promise.reject(new Error('Rust Station view endpoint has not been registered'));window.NiagaraWorkbenchViews={...module,registry:module.createNiagaraViewRegistry({openView:view=>window.NiagaraWorkbench.openView(view),request,log}),setStationRequest(handler){if(typeof handler!=='function')throw new TypeError('Station request handler must be a function');stationRequest=handler;log('Rust Station view request adapter registered.')}};log('Niagara manager, Learn, template, field-editor, wizard and file-view adapters loaded.');}).catch(error=>{log('View adapter load failed: '+error.message);setStatus('Niagara view adapters unavailable')});
