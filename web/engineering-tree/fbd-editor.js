/* AVIC FBD / Wire Sheet editor surface.
 * Point references are session-local until the Rust FBD document/command API is connected.
 * Executable component definitions must come from the Rust Component Registry; this client
 * deliberately does not fabricate block types or claim that a local draft is persisted.
 */
const state={host:null,selectedNode:null,items:[],sequence:0,zoom:1,drag:null};
const $=id=>document.getElementById(id);
const ru=()=>document.documentElement.lang!=="en";
const text=(ruText,enText)=>ru()?ruText:enText;
function element(tag,className,label){
 const node=document.createElement(tag);
 if(className)node.className=className;
 if(label!==undefined)node.textContent=label;
 return node;
}
function setStatus(message){const status=$("status-message");if(status)status.textContent=message;}
function renderInspector(item){
 const host=$("inspector-content");if(!host)return;
 host.replaceChildren();
 const heading=element("strong","fbd-inspector-heading",item?item.label:text("FBD Wire Sheet","FBD Wire Sheet"));
 host.append(heading);
 if(!item){
  host.append(element("p","fbd-muted",text("Выберите ссылку на точку на листе.","Select a point reference on the sheet.")));
  return;
 }
 const rows=[
  [text("Тип","Type"),"Point Reference"],
  [text("Имя","Name"),item.label],
  [text("Node ID","Node ID"),item.node.node_id],
  [text("Объект","Object kind"),item.node.kind],
  [text("Revision","Revision"),item.node.object_revision??"—"],
  [text("Состояние","Config state"),item.node.config_state??"—"]
 ];
 const table=element("dl","fbd-inspector-grid");
 for(const [key,value] of rows){table.append(element("dt","",key),element("dd","",String(value)));}
 host.append(table,element("p","fbd-muted",text("Ссылка добавлена только в локальный черновик вкладки. Для сохранения требуется Rust FBD Document API.","This reference exists only in this tab's local draft. Saving requires the Rust FBD Document API.")));
}
function updateToolbar(){
 const add=$("fbd-add-point");
 if(add)add.disabled=state.selectedNode?.kind!=="point";
 const count=$("fbd-item-count");
 if(count)count.textContent=text("Ссылок на точки: ","Point references: ")+state.items.length;
 const zoom=$("fbd-zoom");
 if(zoom)zoom.textContent=Math.round(state.zoom*100)+"%";
}
function renderItems(){
 const layer=$("fbd-node-layer");if(!layer)return;
 layer.replaceChildren();
 for(const item of state.items){
  const card=element("button","fbd-point-node"+(item.id===state.activeId?" selected":""),null);
  card.type="button";card.style.left=item.x+"px";card.style.top=item.y+"px";
  card.dataset.itemId=item.id;
  const kind=element("span","fbd-node-kind",text("ССЫЛКА НА ТОЧКУ","POINT REFERENCE"));
  const name=element("strong","fbd-node-name",item.label);
  const id=element("small","fbd-node-id",item.node.node_id);
  const footer=element("span","fbd-node-footer",text("Вход / источник данных","Input / data source"));
  card.append(kind,name,id,footer);
  card.addEventListener("click",()=>{state.activeId=item.id;renderItems();renderInspector(item);});
  card.addEventListener("pointerdown",event=>{
   if(event.button!==0)return;
   state.drag={id:item.id,startX:event.clientX,startY:event.clientY,originX:item.x,originY:item.y};
   card.setPointerCapture(event.pointerId);
  });
  card.addEventListener("pointermove",event=>{
   if(!state.drag||state.drag.id!==item.id)return;
   const rect=layer.getBoundingClientRect();
   item.x=Math.max(12,Math.min(rect.width-220,state.drag.originX+event.clientX-state.drag.startX));
   item.y=Math.max(12,Math.min(rect.height-112,state.drag.originY+event.clientY-state.drag.startY));
   card.style.left=item.x+"px";card.style.top=item.y+"px";
  });
  card.addEventListener("pointerup",()=>{state.drag=null;});
  card.addEventListener("pointercancel",()=>{state.drag=null;});
  layer.append(card);
 }
 updateToolbar();
}
function addSelectedPoint(){
 const node=state.selectedNode;
 if(!node||node.kind!=="point")return;
 if(state.items.some(item=>item.node.node_id===node.node_id)){
  setStatus(text("Эта точка уже добавлена на лист.","This point is already on the sheet."));
  return;
 }
 const item={id:"point-ref-"+(++state.sequence),node,label:node.display_name||node.node_id,x:24+((state.items.length%3)*36),y:24+(Math.floor(state.items.length/3)*132)};
 state.items.push(item);state.activeId=item.id;renderItems();renderInspector(item);
 setStatus(text("Точка добавлена в локальный черновик FBD. Сохранение пока недоступно.","Point added to the local FBD draft. Saving is not available yet."));
}
function mount(host){
 state.host=host;state.items=[];state.activeId=null;state.sequence=0;state.zoom=1;
 const root=element("section","fbd-editor");
 const heading=element("div","fbd-editor-heading");
 const headingText=element("div","fbd-heading-copy");
 headingText.append(element("h2","", "FBD / Wire Sheet"),element("p","",text("Визуальная логика Station · общий каталог точек","Station visual logic · shared point catalog")));
 const draft=element("span","fbd-draft-badge",text("Локальный черновик","Local draft"));
 heading.append(headingText,draft);
 const toolbar=element("div","fbd-toolbar");
 const add=element("button","fbd-tool-primary","＋ "+text("Добавить выбранную точку","Add selected point"));
 add.id="fbd-add-point";add.type="button";add.disabled=true;add.addEventListener("click",addSelectedPoint);
 const fit=element("button","fbd-tool","Fit");fit.type="button";fit.addEventListener("click",()=>{state.zoom=1;applyZoom();});
 const minus=element("button","fbd-tool","−");minus.type="button";minus.addEventListener("click",()=>{state.zoom=Math.max(.5,state.zoom-.1);applyZoom();});
 const plus=element("button","fbd-tool","＋");plus.type="button";plus.addEventListener("click",()=>{state.zoom=Math.min(1.8,state.zoom+.1);applyZoom();});
 const zoomLabel=element("span","fbd-zoom","100%");zoomLabel.id="fbd-zoom";
 const spacer=element("span","fbd-toolbar-spacer");
 const save=element("button","fbd-tool","▣ "+text("Сохранить","Save"));save.type="button";save.disabled=true;save.title=text("Ожидает Rust FBD Document / Command API","Waiting for Rust FBD Document / Command API");
 toolbar.append(add,fit,minus,plus,zoomLabel,spacer,save);
 const body=element("div","fbd-editor-body");
 const palette=element("aside","fbd-palette");
 palette.append(element("strong","fbd-panel-title",text("Палитра компонентов","Component Palette")));
 const pending=element("div","fbd-registry-pending");
 pending.append(element("span","fbd-pending-icon","▦"),element("strong","",text("Каталог компонентов Rust","Rust Component Registry")),element("p","",text("Типы FBD, порты и типы данных будут загружаться из канонического Rust Registry. Непроверенные блоки здесь не создаются.","FBD types, ports and data types will be loaded from the canonical Rust Registry. Unverified blocks are not fabricated here.")));
 palette.append(pending,element("div","fbd-palette-groups",text("Логика · Математика · Время · Регуляторы","Logic · Math · Timing · Controllers")));
 const stage=element("div","fbd-stage");
 const stageHeader=element("div","fbd-stage-header");
 stageHeader.append(element("strong","",text("Wire Sheet","Wire Sheet")),element("span","fbd-item-count","Ссылок на точки: 0"));
 stageHeader.lastChild.id="fbd-item-count";
 const viewport=element("div","fbd-canvas-viewport");
 const canvas=element("div","fbd-canvas");
 const layer=element("div","fbd-node-layer");layer.id="fbd-node-layer";
 canvas.append(layer);viewport.append(canvas);
 const empty=element("div","fbd-canvas-empty");
 empty.append(element("strong","",text("Рабочий лист готов","Wire Sheet ready")),element("p","",text("Выберите Point в дереве Nav и нажмите «Добавить выбранную точку». Компоненты логики появятся после подключения Rust Component Registry.","Select a Point in Nav and choose Add selected point. Logic components will appear when the Rust Component Registry is connected.")));
 layer.append(empty);
 const footer=element("div","fbd-stage-footer",text("Черновик вкладки · не сохранён в Station · выполнение не запускается из браузера","Tab draft · not saved to Station · execution is not started by the browser"));
 stage.append(stageHeader,viewport,footer);
 body.append(palette,stage);
 const notice=element("div","fbd-editor-notice");
 notice.append(element("span","","ⓘ"),element("p","",text("Редактор уже связан с Navigator на уровне выбора Point. Схема, компиляция, проверка портов и запись в Station будут выполняться только через Rust FBD API; до его подключения кнопка сохранения отключена.","The editor is connected to Navigator point selection. Graph persistence, compilation, port validation and Station writes will be handled only by the Rust FBD API; Save remains disabled until that API is connected.")));
 root.append(heading,toolbar,body,notice);host.replaceChildren(root);
 updateToolbar();renderInspector(null);
 function applyZoom(){canvas.style.transform="scale("+state.zoom+")";canvas.style.transformOrigin="top left";updateToolbar();}
}
document.addEventListener("avic:mount-fbd",event=>{if(event.detail?.host)mount(event.detail.host);});
document.addEventListener("avic:view-activated",event=>{if(event.detail?.kind==="fbd-editor")updateToolbar();});
document.addEventListener("avic:node-selected",event=>{
 state.selectedNode=event.detail?.node||null;
 if($("fbd-add-point"))updateToolbar();
});

document.addEventListener("avic:project-changed",()=>{
 state.selectedNode=null;state.items=[];state.activeId=null;
 if($("fbd-node-layer")){renderItems();renderInspector(null);}
 updateToolbar();
});
