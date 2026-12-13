/* AVIC Page Authoring and End-user Presentation workspace.
 * Preview values are explicitly sample data. Published-page delivery and live bindings
 * must be supplied by the Rust Station Presentation API before production use.
 */
const isEn=()=>document.documentElement.lang==="en";
const tr=(ru,en)=>isEn()?en:ru;
const pages=[
 {id:"overview",ru:"Обзор объекта",en:"Site Overview",kind:"dashboard"},
 {id:"ahu-01",ru:"Приточная установка AHU-01",en:"Air Handling Unit AHU-01",kind:"ahu"},
 {id:"alarms",ru:"Аварии и события",en:"Alarms & Events",kind:"alarms"},
 {id:"trends",ru:"Тренды",en:"Trends",kind:"trends"}
];
function el(tag,cls,text){const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n;}
function mount(host){
 let active="overview",mode="preview";
 const root=el("div","presentation-workspace");host.replaceChildren(root);
 function render(){
  root.replaceChildren();
  const hero=el("section","presentation-hero");
  const copy=el("div");copy.append(el("h2",null,tr("Страницы конечного пользователя","End-user pages")),el("p",null,tr("Инженер создаёт страницы станции, связывает графические элементы с точками и публикует результат. Пользователь открывает опубликованный интерфейс в обычном браузере — без инженерного Workbench.","Engineers author Station pages, bind graphics to points, and publish them. End users open the published interface in a regular browser — without the engineering Workbench.")));
  const actions=el("div","presentation-actions");
  const editor=el("button",mode==="editor"?"primary":"",tr("Редактор страниц","Page editor"));editor.type="button";editor.addEventListener("click",()=>{mode="editor";render();});
  const preview=el("button",mode==="preview"?"primary":"",tr("Просмотр пользователя","End-user preview"));preview.type="button";preview.addEventListener("click",()=>{mode="preview";render();});
  const publish=el("button",null,tr("Публикация — API не подключён","Publish — API not connected"));publish.type="button";publish.disabled=true;publish.title=tr("Публикация станет доступна после подключения Rust Publish/Deployment API и проверки прав.","Publishing requires the Rust Publish/Deployment API and authorization.");publish.style.opacity=".55";publish.style.cursor="not-allowed";
  actions.append(editor,preview,publish);hero.append(copy,actions);root.append(hero);
  root.append(el("div","presentation-warning",tr("Демонстрационный просмотр: показанные значения и аварии — образец интерфейса, не данные реального оборудования. Live bindings, авторизация конечных пользователей и доставка опубликованных страниц ещё должны быть подключены к Rust Station Runtime.","Demonstration preview: values and alarms shown here are sample UI data, not live equipment data. Live bindings, end-user authentication, and published-page delivery still need to be connected to the Rust Station Runtime.")));
  const layout=el("div","presentation-layout"),list=el("aside","presentation-page-list"),canvas=el("section","presentation-canvas");
  list.append(el("h3",null,tr("Страницы станции","Station pages")));
  for(const page of pages){const b=el("button","presentation-page-button"+(active===page.id?" active":""));b.type="button";b.append(el("span",null,tr(page.ru,page.en)),el("small",null,page.id));b.addEventListener("click",()=>{active=page.id;render();});list.append(b);}
  const selected=pages.find(p=>p.id===active)||pages[0];
  const head=el("div","presentation-canvas-head");head.append(el("strong",null,tr(selected.ru,selected.en)),el("span",null,mode==="preview"?tr("Предпросмотр браузера","Browser preview"):tr("Макет страницы","Page layout")));canvas.append(head);
  const body=el("div","presentation-canvas-body");
  if(mode==="preview")body.append(renderEndUser(selected));
  else body.append(renderEditor(selected));
  canvas.append(body);layout.append(list,canvas);root.append(layout);
 }
 function renderEndUser(page){
  const shell=el("div","presentation-enduser");
  const header=el("div","presentation-enduser-header");header.append(el("strong",null,"AVIC · "+tr("Объект: Центральная котельная","Site: Central Plant")),el("span",null,tr("Пользователь: demo.operator · образец","User: demo.operator · sample")));shell.append(header);
  const grid=el("div","presentation-dashboard");
  const kpis=page.kind==="ahu"?[["Температура подачи","18.6 °C","Норма"],["Температура обратки","22.1 °C","Норма"],["Расход воздуха","8 420 м³/ч","Норма"],["Состояние вентилятора","Работа","Включён"]]:[["Оборудование","24","всего"],["В работе","19","единиц"],["Аварии","2","требуют внимания"],["Энергия сегодня","1 284 kWh","образец"]];
  for(const [name,value,note] of kpis){const k=el("div","presentation-kpi");k.append(el("small",null,name),el("strong",null,value),el("em",null,note));grid.append(k);}
  if(page.kind==="alarms"){
   const side=el("section","presentation-side");side.style.gridColumn="span 4";side.append(el("h3",null,tr("Последние события (образец)","Recent events (sample)")));
   for(const line of ["10:42 · AHU-01 · Фильтр: перепад давления выше нормы","10:18 · Boiler-02 · Температура подачи восстановлена","09:56 · Pump-03 · Потеря связи (кратковременно)"]){side.append(el("p","presentation-alarm",line));}grid.append(side);
  }else if(page.kind==="trends"){
   const trend=el("section","presentation-side");trend.style.gridColumn="span 4";trend.append(el("h3",null,tr("Тренд температуры · 24 часа (макет)","Temperature trend · 24 hours (mockup)")));
   const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");svg.setAttribute("viewBox","0 0 700 150");svg.setAttribute("width","100%");svg.setAttribute("role","img");svg.setAttribute("aria-label","Sample trend chart");
   for(let y=20;y<=130;y+=27){const line=document.createElementNS(svg.namespaceURI,"line");line.setAttribute("x1","0");line.setAttribute("x2","700");line.setAttribute("y1",String(y));line.setAttribute("y2",String(y));line.setAttribute("stroke","#e2e7eb");svg.append(line);}
   const path=document.createElementNS(svg.namespaceURI,"path");path.setAttribute("d","M0 105 L55 96 L110 101 L165 72 L220 78 L275 62 L330 70 L385 45 L440 54 L495 37 L550 48 L605 30 L660 41 L700 26");path.setAttribute("fill","none");path.setAttribute("stroke","#66839d");path.setAttribute("stroke-width","3");svg.append(path);trend.append(svg);grid.append(trend);
  }else{
   const mimic=el("section","presentation-mimic");mimic.append(el("h3",null,page.kind==="ahu"?tr("AHU-01 · Приточная установка","AHU-01 · Air Handling Unit"):tr("Состояние инженерных систем","Building systems status")));
   const equipment=el("div","presentation-equipment");
   equipment.append(el("div","presentation-unit",tr("Наружный воздух","Outside air")),el("div","presentation-duct"),el("div","presentation-unit",tr("Фильтр","Filter")));
   const fan=el("div","presentation-fan","✥");equipment.append(el("div","presentation-duct"),fan,el("div","presentation-duct"),el("div","presentation-unit",tr("Нагреватель","Heater")),el("div","presentation-duct"),el("div","presentation-unit",tr("Подача","Supply")));
   mimic.append(equipment,el("p",null,tr("Пример мнемосхемы. В реальной странице значения, состояния и команды приходят через Point Bindings из Rust Runtime.","Sample mimic. In a real page, values, states and commands are provided through Point Bindings from the Rust Runtime.")));grid.append(mimic);
   const side=el("aside","presentation-side");side.append(el("h3",null,tr("Состояние","Status")),el("p",null,tr("Вентилятор: Работа","Fan: Running")),el("p",null,tr("Клапан: 35%","Damper: 35%")),el("p","presentation-alarm",tr("Аварии: 2 · образец","Alarms: 2 · sample")));grid.append(side);
  }
  shell.append(grid);const foot=el("div","presentation-page-footer");foot.append(el("span",null,"AVIC Station · "+tr("демонстрационный экран","sample screen")),el("span",null,tr("Адаптивный Web UI · ПК / планшет / телефон","Responsive Web UI · desktop / tablet / phone")));shell.append(foot);return shell;
 }
 function renderEditor(page){
  const box=el("div");box.append(el("h3",null,tr("Состав страницы","Page composition")));
  const items=page.kind==="ahu"?["SVG: AHU housing","SVG: Filter","SVG: Heating coil","SVG: Fan","Point binding: supply_temperature","Point binding: fan_status","Command binding: fan_enable"]:["Header / Site navigation","Equipment status cards","Graphics / SVG widgets","Point bindings","Alarm / Trend widgets"];
  for(const item of items){const row=el("div","presentation-editor-note",item);box.append(row);}
  box.append(el("div","presentation-editor-note",tr("Следующий инженерный шаг: drag-and-drop SVG-компонентов, выбор точки из Navigator, настройка read/write binding, проверка типов и прав, сохранение версии страницы в Station Model.","Next engineering step: drag-and-drop SVG components, select points from Navigator, configure read/write bindings, validate types and permissions, and save the page version in the Station Model.")));
  return box;
 }
 render();
}
document.addEventListener("avic:mount-presentation",event=>{const host=event.detail?.host;if(host)mount(host);});
