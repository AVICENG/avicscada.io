/* Workbench Shell module: language, preferences and dock layout.
 * This module owns shell-level presentation only. Engineering state and commands
 * remain in the Rust API / Navigator module.
 */
const $ = (id) => document.getElementById(id);
export const workbenchI18n = {
  ru: {
    menus:["Файл","Правка","Вид","Поиск","Закладки","Инструменты","Окно","Справка"],
    network:"Моя сеть", project:"Проект", currentProject:"Проект", viewMode:"AVIC · Инженерная среда", paletteComponents:"Компоненты", paletteNote:"Палитра подключается к Rust Component Registry. Пока каталог блоков не подключён, фиктивные элементы не отображаются.",
    consoleText:"AVIC Engineering Workbench · Rust Engineering API · ожидание подключения", footer:"Rust управляет моделью и Runtime · HTML5-клиент · режим чтения", searchShortcut:"Ctrl K", searchRun:"Выполнить поиск", searchClear:"Очистить поиск",
    nav:"Навигация", palette:"Палитра", myNetwork:"Моя сеть", projectId:"ID проекта", open:"Открыть",
    inspector:"Инспектор", properties:"Свойства", propertySheet:"Панель свойств", chooseObject:"Выберите объект в навигации",
    refreshRuntime:"Обновить Runtime", bottom:["Консоль","Проверка","События","Задачи"],
    search:"Поиск объектов…", emptyTitle:"Рабочая область пуста", emptyBody:"Выберите объект в дереве навигации, чтобы открыть его свойства.",
    noSelection:"Объект не выбран", inspectorHint:"Сведения об объекте и его конфигурации.",
    openModules:"Модули", openPresentation:"Страницы", language:"EN", navResize:"Изменить ширину дерева", inspectorResize:"Изменить ширину инспектора", bottomResize:"Изменить высоту нижней панели",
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
    menus:["File","Edit","View","Search","Bookmarks","Tools","Window","Help"],
    network:"My Network", project:"Project", currentProject:"Project", viewMode:"AVIC · Engineering", paletteComponents:"Components", paletteNote:"Palette is supplied by the Rust Component Registry. No placeholder components are shown before the registry is connected.",
    consoleText:"AVIC Engineering Workbench · Rust Engineering API · waiting for connection", footer:"Rust owns model & runtime · HTML5 client · read-only", searchShortcut:"Ctrl K", searchRun:"Search", searchClear:"Clear search",
    nav:"Nav", palette:"Palette", myNetwork:"My Network", projectId:"Project ID", open:"Open",
    inspector:"Inspector", properties:"Properties", propertySheet:"Property Sheet", chooseObject:"Select an object in Nav",
    refreshRuntime:"Refresh Runtime", bottom:["Console","Validation","Events","Jobs"],
    search:"Search objects…", emptyTitle:"Workspace is empty", emptyBody:"Select an object in the navigation tree to open its Property Sheet.",
    noSelection:"No object selected", inspectorHint:"Object details and configuration.",
    openModules:"Modules", openPresentation:"Pages", language:"RU", navResize:"Resize navigation tree", inspectorResize:"Resize inspector", bottomResize:"Resize bottom panel",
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
export const getWorkbenchLanguage = () => workbenchLanguage;
function applyWorkbenchLanguage(language) {
  workbenchLanguage = language === "en" ? "en" : "ru";
  localStorage.setItem("avic-workbench-language", workbenchLanguage);
  const t = workbenchI18n[workbenchLanguage];
  document.documentElement.lang = workbenchLanguage;
  document.querySelectorAll(".menubar .menu-label").forEach((node,index)=>{ if(t.menus[index]) node.textContent=t.menus[index]; });
  const setText=(id,value)=>{const node=$(id);if(node)node.textContent=value;};
  setText("language-toggle",t.language);
  setText("open-module-catalog",t.openModules);
  setText("open-presentation-workspace",t.openPresentation);
  setText("toolbar-network",t.network);
  setText("current-path",t.currentProject);
  setText("view-mode-label",t.viewMode);
  setText("palette-components-label",t.paletteComponents);
  setText("palette-note",t.paletteNote);
  setText("console-content",t.consoleText);
  setText("footer-contract",t.footer);
  const searchShortcut=document.querySelector(".quick-search kbd");if(searchShortcut)searchShortcut.textContent=t.searchShortcut;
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
  const inspectorMeta=document.querySelector("#inspector-panel .dock-heading span");
  if(inspectorMeta)inspectorMeta.textContent=t.properties;
  const inspectorTabs=document.querySelectorAll("[data-inspector-tab]");
  if(inspectorTabs[0])inspectorTabs[0].textContent=t.inspector;
  if(inspectorTabs[1]){
    const count=inspectorTabs[1].querySelector("span");
    inspectorTabs[1].firstChild.nodeValue=workbenchLanguage==="en"?"Search ":"Поиск ";
    if(count)inspectorTabs[1].append(count);
  }
  const searchSidebarTitle=$("search-sidebar-title");
  if(searchSidebarTitle)searchSidebarTitle.textContent=workbenchLanguage==="en"?"Search Results":"Результаты поиска";
  const projectLabel=document.querySelector('label[for="project-id"]');
  if(projectLabel)projectLabel.textContent=t.projectId;
  const openButton=document.querySelector("#project-form button[type=submit]");
  if(openButton)openButton.textContent=t.open;
  const search=$("quick-search");if(search)search.placeholder=t.search;
  const searchRun=$("run-quick-search");if(searchRun){searchRun.title=t.searchRun;searchRun.setAttribute("aria-label",t.searchRun);}
  const searchClear=$("clear-quick-search");if(searchClear){searchClear.title=t.searchClear;searchClear.setAttribute("aria-label",t.searchClear);}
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
document.addEventListener("keydown",event=>{
  if(!(event.ctrlKey||event.metaKey)||event.altKey)return;
  if(event.key.toLowerCase()==="k"){
    event.preventDefault();
    $("quick-search")?.focus();
    $("quick-search")?.select();
  }else if(event.shiftKey&&event.key.toLowerCase()==="m"){
    event.preventDefault();
    document.dispatchEvent(new CustomEvent("avic:open-modules"));
  }
});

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
$("open-module-catalog")?.addEventListener("click",()=>document.dispatchEvent(new CustomEvent("avic:open-modules")));
$("open-presentation-workspace")?.addEventListener("click",()=>document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{id:"presentation-workspace",label:workbenchLanguage==="en"?"Pages":"Страницы",title:workbenchLanguage==="en"?"Page Editor & End-user Presentation":"Редактор страниц и отображение пользователям",subtitle:workbenchLanguage==="en"?"Engineering authoring → publish → browser presentation":"Создание инженером → публикация → браузер конечного пользователя",category:"AVIC Web Presentation Runtime",kind:"presentation-workspace"}})));
applyWorkbenchLanguage(workbenchLanguage);
