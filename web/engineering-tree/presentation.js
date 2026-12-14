/* AVIC Page Authoring / End-user Presentation workspace.
 * Uses the Niagara GX/Page model vocabulary. Drafts remain local until a
 * persisted Rust Page API, RBAC checks and Published Station Runtime exist.
 * Never renders fabricated live values or claims a draft is published.
 */
const isEn=()=>document.documentElement.lang==="en";
const tr=(ru,en)=>isEn()?en:ru;
const elementKinds=[
  {kind:"Heading",ru:"Заголовок",en:"Heading"},
  {kind:"Text",ru:"Текст",en:"Text"},
  {kind:"Card",ru:"Карточка",en:"Card"},
  {kind:"PointValue",ru:"Значение точки",en:"Point value"},
  {kind:"Graphic",ru:"Графика",en:"Graphic"},
  {kind:"Image",ru:"Изображение",en:"Image"},
  {kind:"Divider",ru:"Разделитель",en:"Divider"},
  {kind:"Link",ru:"Ссылка",en:"Link"}
];
const makeId=()=>globalThis.crypto?.randomUUID?.()||("draft-"+Date.now().toString(36)+"-"+Math.random().toString(36).slice(2));
function el(tag,cls,text){const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n;}
function mount(host){
  let mode="editor",selectedId=null;
  const draft={id:makeId(),name:tr("Новая страница","New page"),slug:"new-page",viewport:{width:1440,height:900},elements:[]};
  const root=el("div","presentation-workspace");host.replaceChildren(root);
  const apiState=el("div","presentation-warning",tr(
    "Страница пока является локальным черновиком. Rust Page Store, сохранение ревизий, проверка прав, публикация и отдельный пользовательский Runtime ещё не подключены. Данные оборудования здесь не имитируются.",
    "This page is a local draft. Rust Page Store, revision persistence, authorization, publishing and the separate end-user Runtime are not connected yet. Equipment data is never simulated here."
  ));
  function addElement(kind){
    const definition=elementKinds.find(x=>x.kind===kind);if(!definition)return;
    const item={id:makeId(),kind,x:24,y:24+draft.elements.length*64,width:kind==="Heading"?480:kind==="PointValue"?220:320,height:kind==="Heading"?48:kind==="PointValue"?48:64,text:kind==="Heading"?tr("Новый заголовок","New heading"):kind==="PointValue"?tr("Выберите точку в Navigator","Select a point in Navigator"):definition.en,label:definition.en,point_id:null,point_ref:null,graphic_document_id:null,asset_id:null,href:null};
    draft.elements.push(item);selectedId=item.id;render();
  }
  function selected(){return draft.elements.find(x=>x.id===selectedId)||null;}
  function render(){
    root.replaceChildren();
    const hero=el("section","presentation-hero");
    const copy=el("div");
    copy.append(el("h2",null,tr("Страницы конечного пользователя","End-user pages")),
      el("p",null,tr(
        "Инженер собирает страницу из типизированных элементов, связывает их с объектами Station и точками, проверяет и публикует. Конечный пользователь открывает только опубликованные страницы в отдельном браузерном интерфейсе.",
        "Engineers compose pages from typed elements, bind them to Station objects and points, validate and publish. End users access only published pages in a separate browser interface."
      )));
    const actions=el("div","presentation-actions");
    const editor=el("button",mode==="editor"?"primary":"",tr("Редактор","Editor"));editor.type="button";editor.addEventListener("click",()=>{mode="editor";render();});
    const preview=el("button",mode==="preview"?"primary":"",tr("Просмотр пользователя","End-user view"));preview.type="button";preview.addEventListener("click",()=>{mode="preview";render();});
    const publish=el("button",null,tr("Опубликовать · недоступно","Publish · unavailable"));publish.type="button";publish.disabled=true;
    publish.title=tr("Нужны Rust Page Store, validation, RBAC и Published Station Runtime.","Requires Rust Page Store, validation, RBAC and Published Station Runtime.");
    actions.append(editor,preview,publish);hero.append(copy,actions);root.append(hero,apiState);
    const layout=el("div","presentation-layout");
    const list=el("aside","presentation-page-list");
    const canvas=el("section","presentation-canvas");
    list.append(el("h3",null,tr("Черновики этой сессии","Session drafts")));
    const pageButton=el("button","presentation-page-button active");
    pageButton.type="button";pageButton.append(el("span",null,draft.name),el("small",null,tr("Не сохранена · локально","Unsaved · local only")));list.append(pageButton);
    canvas.append(el("div","presentation-canvas-head",tr("Рабочая страница","Page workspace")));
    if(mode==="editor")renderEditor(canvas);else renderEndUser(canvas);
    layout.append(list,canvas);root.append(layout);
  }
  function renderEditor(canvas){
    const body=el("div","presentation-canvas-body");
    const toolbar=el("div","presentation-actions");
    for(const def of elementKinds){const b=el("button","secondary-button",tr(def.ru,def.en));b.type="button";b.addEventListener("click",()=>addElement(def.kind));toolbar.append(b);}
    body.append(toolbar);
    const work=el("div","presentation-authoring-grid");
    const stage=el("section","presentation-authoring-stage");
    stage.append(el("h3",null,draft.name),el("p","presentation-editor-note",tr("Область страницы · 1440 × 900 · черновик","Page canvas · 1440 × 900 · draft")));
    if(!draft.elements.length){
      stage.append(el("div","empty-state",tr("Страница пуста. Добавьте элемент из панели инструментов.","The page is empty. Add an element from the toolbar.")));
    }else{
      for(const item of draft.elements){
        const row=el("button","presentation-editor-note"+(item.id===selectedId?" active":""),item.text||item.label||item.kind);
        row.type="button";row.addEventListener("click",()=>{selectedId=item.id;render();});stage.append(row);
      }
    }
    const inspector=el("aside","presentation-side");
    inspector.append(el("h3",null,tr("Свойства элемента","Element properties")));
    const item=selected();
    if(item){
      const label=el("label",null,tr("Текст / подпись","Text / label"));
      const input=el("input");input.type="text";input.value=item.text||"";input.addEventListener("input",()=>{item.text=input.value;});
      label.append(input);inspector.append(label);
      inspector.append(el("p","presentation-editor-note",tr("Тип элемента: ","Element type: ")+item.kind));
      if(item.kind==="PointValue"){
        inspector.append(el("p","presentation-editor-note",item.point_ref
          ?tr("Каноническая ссылка: ","Canonical reference: ")+item.point_ref
          :tr("Связь не задана. Выберите Point в Navigator слева.","No binding. Select a Point in the Navigator.")));
        if(item.point_id)inspector.append(el("p","presentation-editor-note",tr("Rust Point ID: ","Rust Point ID: ")+item.point_id));
      }
      if(item.kind==="Graphic")inspector.append(el("p","presentation-editor-note",tr("Graphic reference будет доступен после подключения Graphics Page Registry.","Graphic reference will be available when Graphics Page Registry is connected.")));
      const remove=el("button","secondary-button",tr("Удалить элемент","Remove element"));remove.type="button";remove.addEventListener("click",()=>{draft.elements=draft.elements.filter(x=>x.id!==item.id);selectedId=null;render();});inspector.append(remove);
    }else inspector.append(el("p","presentation-editor-note",tr("Выберите элемент на странице.","Select an element on the page.")));
    work.append(stage,inspector);body.append(work);
    body.append(el("p","presentation-editor-note",tr(
      "Черновик существует только в памяти вкладки. Сохранение и публикация намеренно отключены до появления транзакционного Rust API.",
      "The draft exists only in this browser tab's memory. Save and publish are intentionally unavailable until the transactional Rust API exists."
    )));
    canvas.append(body);
  }
  function renderEndUser(canvas){
    const body=el("div","presentation-canvas-body");
    const shell=el("div","presentation-enduser");
    shell.append(el("div","presentation-enduser-header",tr("AVIC · Пользовательская страница","AVIC · End-user page")));
    shell.append(el("div","presentation-warning",tr(
      "Нет опубликованной страницы для этой сессии. Инженерный черновик не показывается конечному пользователю.",
      "No published page is available for this session. Engineering drafts are not exposed to end users."
    )));
    const stage=el("section","presentation-mimic");
    stage.append(el("h3",null,tr("Опубликованные страницы станции","Published Station pages")));
    stage.append(el("p",null,tr("Опубликованное содержимое отсутствует. Локальные инженерные черновики не доступны конечному пользователю.","No published content is available. Local engineering drafts are not exposed to end users.")));
    shell.append(stage);body.append(shell);canvas.append(body);
  }
  document.addEventListener("avic:node-selected",event=>{
    const node=event.detail?.node;
    const item=selected();
    if(!node||!item||item.kind!=="PointValue")return;
    if(node.kind!=="point"&&node.kind!=="virtual-point"&&node.kind!=="derived-point")return;
    event.preventDefault();
    const canonicalParts=String(node.node_id).split("/");
    const stationId=canonicalParts.length>=4?canonicalParts[2]:null;
    const pointId=canonicalParts.length>=4?canonicalParts.slice(3).join("/"):null;
    if(!stationId||!pointId)return;
    item.point_id=pointId;
    item.point_ref=node.node_id;
    item.text=node.display_name||node.node_id;
    // The view manager moves the workspace root out of the mount host when a tab is activated.
    // The root node remains connected to the active tab content, so host.isConnected is not a valid guard.
    if(mode==="editor")render();
  });
  render();
}
document.addEventListener("avic:mount-presentation",event=>{const host=event.detail?.host;if(host)mount(host);});
