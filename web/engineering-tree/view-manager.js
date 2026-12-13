/* AVIC Workbench multi-view host.
 * Keeps editor tabs independent while reusing the central content surface.
 * A module is marked informational until its actual editor/API is connected.
 */
const host=document.querySelector(".center-dock");
const tabStrip=document.querySelector(".view-tabs");
const content=document.getElementById("detail-content");
const title=document.getElementById("detail-title");
const subtitle=document.getElementById("detail-subtitle");
const refresh=document.getElementById("refresh-runtime");
if(host&&tabStrip&&content&&title&&subtitle){
 const views=[];
 let activeId="property-sheet";
 const initial={id:activeId,label:"Property Sheet",subtitle:"Выберите объект в Nav",title:"Property Sheet",content:document.createElement("div"),refreshDisabled:true,kind:"native"};
 initial.content.replaceChildren(...content.childNodes);
 views.push(initial);
 const tabHost=document.getElementById("view-tab-list");

 function persistActive(){
  const current=views.find(v=>v.id===activeId);if(!current)return;
  current.title=title.textContent;current.subtitle=subtitle.textContent;
  current.content.replaceChildren(...content.childNodes);
  current.refreshDisabled=refresh?.disabled??true;
 }
 function activate(id){
  persistActive();
  const view=views.find(v=>v.id===id);if(!view)return;
  activeId=id;title.textContent=view.title||view.label;subtitle.textContent=view.subtitle||"";
  content.replaceChildren(...view.content.childNodes);
  if(refresh)refresh.disabled=view.refreshDisabled;
  renderTabs();
  document.dispatchEvent(new CustomEvent("avic:view-activated",{detail:{id:view.id,kind:view.kind}}));
 }
 function renderTabs(){
  tabHost.replaceChildren();
  for(const view of views){
   const tab=document.createElement("div");tab.className="view-tab"+(view.id===activeId?" active":"");
   tab.setAttribute("role","tab");tab.setAttribute("aria-selected",String(view.id===activeId));tab.tabIndex=0;
   const label=document.createElement("button");label.type="button";label.className="view-tab-select";label.textContent=view.label;label.addEventListener("click",()=>activate(view.id));
   const close=document.createElement("button");close.type="button";close.className="view-tab-close";close.textContent="×";close.title="Закрыть представление";close.setAttribute("aria-label","Закрыть "+view.label);
   close.addEventListener("click",event=>{event.stopPropagation();closeView(view.id);});
   tab.append(label,close);tabHost.append(tab);
   tab.addEventListener("keydown",event=>{if(event.key==="Enter"||event.key===" "){event.preventDefault();activate(view.id);}});
  }
 }
 function closeView(id=activeId){
  if(views.length<=1)return;
  const index=views.findIndex(v=>v.id===id);if(index<0)return;
  views.splice(index,1);
  if(activeId===id){const next=views[Math.max(0,index-1)]||views[0];activeId="";activate(next.id);}
  else renderTabs();
 }
 function mountSearchWorkspace(view){
  if(view.mounted)return;
  const en=document.documentElement.lang==="en";
  const panel=document.createElement("section");panel.className="search-workspace";
  const heading=document.createElement("h2");heading.textContent=en?"Search":"Поиск";
  const intro=document.createElement("p");intro.textContent=en?"Search the current Project through the Rust Engineering API. Results appear in SearchSideBar and Navigator.":"Поиск по текущему Project через Rust Engineering API. Результаты отображаются в SearchSideBar и Navigator.";
  const form=document.createElement("form");form.className="search-workspace-form";
  const queryLabel=document.createElement("label");queryLabel.textContent=en?"Search query":"Поисковый запрос";
  const query=document.createElement("input");query.type="search";query.name="query";query.required=true;query.placeholder=en?"Object name or partial name":"Имя объекта или часть имени";query.autocomplete="off";
  queryLabel.append(query);
  const scopeLabel=document.createElement("label");scopeLabel.textContent=en?"Search scope":"Область поиска";
  const scope=document.createElement("select");scope.name="scope";
  const projectScope=document.createElement("option");projectScope.value="tree";projectScope.textContent=en?"Current Project tree":"Текущее дерево Project";scope.append(projectScope);
  scopeLabel.append(scope);
  const submit=document.createElement("button");submit.type="submit";submit.textContent=en?"Search":"Найти";
  const note=document.createElement("p");note.className="search-workspace-note";note.textContent=en?"SearchService / SearchScope / SearchParams / SearchTask / SearchResultSet define the target contract. Only the Project tree provider is connected; history, alarms, files and graphics require their Rust providers.":"SearchService / SearchScope / SearchParams / SearchTask / SearchResultSet — целевой контракт. Сейчас подключён только провайдер дерева Project; история, тревоги, файлы и графика появятся после реализации соответствующих Rust providers.";
  form.append(queryLabel,scopeLabel,submit);
  form.addEventListener("submit",event=>{
   event.preventDefault();
   const value=query.value.trim();if(!value)return;
   const quickSearch=document.getElementById("quick-search");if(quickSearch)quickSearch.value=value;
   document.dispatchEvent(new CustomEvent("avic:run-tree-search",{detail:{query:value}}));
  });
  panel.append(heading,intro,form,note);view.content.replaceChildren(panel);view.mounted=true;
 }
 const inspectorTabButtons=Array.from(document.querySelectorAll("[data-inspector-tab]"));
 const inspectorPanel=document.getElementById("inspector-panel");
 const searchPanel=document.getElementById("search-sidebar-content");
 const searchList=document.getElementById("search-results-list");
 const searchCount=document.getElementById("search-results-count");
 const searchSummary=document.getElementById("search-sidebar-summary");
 let currentSearchResultIndex=-1;
 function activateInspectorDockTab(name){
  const search=name==="search";
  if(inspectorPanel)inspectorPanel.hidden=search;
  if(searchPanel)searchPanel.hidden=!search;
  for(const button of inspectorTabButtons){
   const active=button.dataset.inspectorTab===name;
   button.classList.toggle("active",active);button.setAttribute("aria-selected",String(active));
  }
 }
 inspectorTabButtons.forEach(button=>button.addEventListener("click",()=>activateInspectorDockTab(button.dataset.inspectorTab)));
 function emptySearchResults(message){
  if(!searchList)return;
  const empty=document.createElement("div");empty.className="search-results-empty";empty.textContent=message;
  searchList.replaceChildren(empty);
 }
 document.addEventListener("avic:search-started",()=>{
  activateInspectorDockTab("search");
  emptySearchResults(document.documentElement.lang==="en"?"Searching the current Project…":"Поиск по текущему Project…");
  if(searchSummary)searchSummary.textContent=document.documentElement.lang==="en"?"Searching…":"Поиск…";
 });
 document.addEventListener("avic:search-results",event=>{
  const detail=event.detail||{},results=Array.isArray(detail.results)?detail.results:[];
  currentSearchResultIndex=-1;
  activateInspectorDockTab("search");
  if(searchCount)searchCount.textContent=String(results.length);
  if(searchSummary)searchSummary.textContent=document.documentElement.lang==="en"?String(results.length)+" found":String(results.length)+" найдено";
  if(!searchList)return;
  searchList.replaceChildren();
  if(!results.length){emptySearchResults(document.documentElement.lang==="en"?"No matching objects in this Project.":"В этом Project совпадений не найдено.");return;}
  for(const node of results){
   const button=document.createElement("button");button.type="button";button.className="search-result-item";button.setAttribute("role","listitem");
   button.dataset.nodeId=node.node_id;
   const name=document.createElement("span");name.className="search-result-name";name.textContent=node.display_name||node.node_id;
   const meta=document.createElement("span");meta.className="search-result-meta";meta.textContent=(node.kind||"Object")+" · "+(node.parent_id||"");
   const id=document.createElement("span");id.className="search-result-id";id.textContent=node.node_id;
   button.append(name,meta,id);
   button.addEventListener("click",()=>{
    currentSearchResultIndex=Array.from(searchList.querySelectorAll(".search-result-item")).indexOf(button);
    const row=Array.from(document.querySelectorAll("#tree-root .tree-row")).find(item=>item.dataset.nodeId===node.node_id);
    if(row){row.click();return;}
    const status=document.getElementById("status-message");
    if(status)status.textContent=document.documentElement.lang==="en"?"This result is no longer present in Navigator. Run the search again.":"Результат отсутствует в Navigator. Выполните поиск повторно.";
   });
   searchList.append(button);
  }
  const note=document.createElement("div");note.className="search-results-empty";
  note.textContent=document.documentElement.lang==="en"?"Select a result to select the same object in Navigator and open its Property Sheet.":"Выберите результат: тот же объект выделится в Navigator и откроется его Property Sheet.";
  searchList.append(note);
 });
 document.addEventListener("avic:search-error",event=>{
  activateInspectorDockTab("search");
  emptySearchResults((document.documentElement.lang==="en"?"Search failed: ":"Ошибка поиска: ")+(event.detail?.message||""));
  if(searchSummary)searchSummary.textContent=document.documentElement.lang==="en"?"Error":"Ошибка";
 });
 document.addEventListener("avic:search-cleared",()=>{
  currentSearchResultIndex=-1;
  if(searchCount)searchCount.textContent="0";
  if(searchSummary)searchSummary.textContent="0";
  emptySearchResults(document.documentElement.lang==="en"?"No results. Search the current Project.":"Нет результатов. Выполните поиск по текущему Project.");
  activateInspectorDockTab("inspector");
 });
 document.addEventListener("avic:node-selected",event=>{
  const selectedId=event.detail?.node?.node_id||"";
  searchList?.querySelectorAll(".search-result-item").forEach(button=>button.setAttribute("aria-current",String(button.dataset.nodeId===selectedId)));
 });
 document.addEventListener("avic:search-result-step",event=>{
  const buttons=Array.from(searchList?.querySelectorAll(".search-result-item")||[]);
  if(!buttons.length){
   const status=document.getElementById("status-message");
   if(status)status.textContent=document.documentElement.lang==="en"?"There are no search results to navigate.":"Нет результатов для перехода.";
   return;
  }
  const step=Number(event.detail?.step)||1;
  currentSearchResultIndex=(currentSearchResultIndex+step+buttons.length)%buttons.length;
  buttons[currentSearchResultIndex].click();
 });
 document.addEventListener("avic:node-breadcrumbs",event=>{
  const detail=event.detail||{};
  const button=Array.from(searchList?.querySelectorAll(".search-result-item")||[]).find(item=>item.dataset.nodeId===detail.nodeId);
  const meta=button?.querySelector(".search-result-meta");
  if(meta&&Array.isArray(detail.path)&&detail.path.length){
   const kind=meta.textContent.split(" · ")[0]||"Object";
   meta.textContent=kind+" · "+detail.path.map(item=>item.display_name).join(" / ");
  }
 });
 function openView(spec){
  if(!spec||!spec.id||!spec.label)return;
  let view=views.find(v=>v.id===spec.id);
  if(!view){view={id:spec.id,label:spec.label,title:spec.label,subtitle:spec.subtitle||"",content:document.createElement("div"),refreshDisabled:true,kind:spec.kind||"module"};views.push(view);}
  view.label=spec.label;view.title=spec.title||spec.label;view.subtitle=spec.subtitle||"";
  view.kind=spec.kind||"module";view.refreshDisabled=true;
  if(view.kind==="search-workspace"){
   mountSearchWorkspace(view);
  }else if(view.kind==="presentation-workspace"){
   if(!view.mounted){
    view.content.replaceChildren();
    document.dispatchEvent(new CustomEvent("avic:mount-presentation",{detail:{host:view.content}}));
    view.mounted=true;
   }
  }else if(view.kind==="fbd-editor"){
   if(!view.mounted){
    view.content.replaceChildren();
    document.dispatchEvent(new CustomEvent("avic:mount-fbd",{detail:{host:view.content}}));
    view.mounted=true;
   }
  }else{
   const panel=document.createElement("section");panel.className="editor-status-surface";
   const eyebrow=document.createElement("div");eyebrow.className="editor-status-eyebrow";eyebrow.textContent=spec.category||"AVIC ENGINEERING MODULE";
   const heading=document.createElement("h2");heading.textContent=spec.label;
   const state=document.createElement("span");state.className="editor-status-state";state.textContent=spec.status||"Интеграция ожидается";
   const description=document.createElement("p");description.textContent=spec.description||"Этот редактор будет подключён к соответствующему Rust API. Сейчас интерактивные операции не заявляются как готовые.";
   const contract=document.createElement("dl");contract.className="editor-contract";
   for(const [k,v] of [["Владелец модели","Rust Core"],["Клиент","HTML5 / JavaScript"],["Исполнение","Station Runtime"]]){
    const dt=document.createElement("dt");dt.textContent=k;const dd=document.createElement("dd");dd.textContent=v;contract.append(dt,dd);
   }
   panel.append(eyebrow,heading,state,description,contract);
   view.content.replaceChildren(panel);
  }
  activate(view.id);
 }
 function activateWorkspaceView(){
  let view=views.find(v=>v.id==="workspace-modules");
  if(!view){view={id:"workspace-modules",label:"SCADA Modules",title:"AVIC SCADA Modules",subtitle:"Unified Workbench · integration status",content:document.createElement("div"),refreshDisabled:true,kind:"module-catalog"};views.push(view);}
  activate("workspace-modules");
 }
 document.addEventListener("avic:activate-workspace-view",activateWorkspaceView);
 function activatePropertySheet(){
  let view=views.find(v=>v.id==="property-sheet");
  if(!view){view={id:"property-sheet",label:"Property Sheet",title:"Property Sheet",subtitle:"Выберите объект в Nav",content:document.createElement("div"),refreshDisabled:true,kind:"native"};views.push(view);}
  activate("property-sheet");
 }
 document.addEventListener("avic:activate-property-sheet",activatePropertySheet);
 document.addEventListener("avic:open-view",event=>openView(event.detail));
 document.addEventListener("avic:register-current-view",event=>{
  const current=views.find(v=>v.id===activeId);if(!current)return;
  const d=event.detail||{};if(d.id){current.id=d.id;activeId=d.id;}
  if(d.label)current.label=d.label;if(d.title)current.title=d.title;
  if(d.subtitle)current.subtitle=d.subtitle;current.kind=d.kind||current.kind;renderTabs();
 });
 document.addEventListener("avic:close-view",()=>closeView());
 function stepView(step){
  const index=views.findIndex(v=>v.id===activeId);
  activate(views[(index+step+views.length)%views.length].id);
 }
 document.addEventListener("avic:next-view",()=>stepView(1));
 document.addEventListener("avic:previous-view",()=>stepView(-1));

 document.addEventListener("keydown",event=>{
  if(!(event.ctrlKey||event.metaKey))return;
  if(event.key==="Tab"){
   event.preventDefault();
   const i=views.findIndex(v=>v.id===activeId);
   const step=event.shiftKey?-1:1;activate(views[(i+step+views.length)%views.length].id);
  }
  if(event.key.toLowerCase()==="w"){event.preventDefault();closeView();}
 });
 renderTabs();
 window.addEventListener("beforeunload",persistActive);
}
