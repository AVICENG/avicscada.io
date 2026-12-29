const $=(selector,root=document)=>root.querySelector(selector);
const esc=value=>String(value??"").replace(/[&<>"']/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]));
const iconMarkup=node=>node.icon_url?'<img class="wb-node-icon" alt="" src="'+esc(node.icon_url)+'">':'<span class="wb-node-icon wb-node-icon-empty" aria-hidden="true"></span>';
const capability=(node,name)=>(node.capabilities||[]).includes(name);
const flatten=(nodes,parent=null)=>nodes.map(node=>({...node,parent_id:node.parent_id??parent}));
function normalize(model){
  if(!model)return [];
  if(Array.isArray(model.nodes))return flatten(model.nodes);
  if(model.root)return flatten([model.root]);
  if(Array.isArray(model))return flatten(model);
  return [];
}
function treeMarkup(nodes,expanded,selected,query=""){
  const byParent=new Map();
  for(const node of nodes){const key=node.parent_id??"";if(!byParent.has(key))byParent.set(key,[]);byParent.get(key).push(node)}
  const matches=(node)=>!query||String(node.display_name||"").toLocaleLowerCase().includes(query.toLocaleLowerCase());
  const render=(parent,depth)=> (byParent.get(parent)||[]).filter(matches).map(node=>{
    const id=String(node.node_id),has=node.has_children===true||byParent.has(id),open=expanded.has(id),active=selected.has(id);
    const children=open?render(id,depth+1):"";
    return '<div class="wb-tree-node" role="treeitem" aria-level="'+(depth+1)+'" aria-expanded="'+(has?String(open):'false')+'" aria-selected="'+String(active)+'" data-node-id="'+esc(id)+'">'+
      '<div class="wb-tree-row'+(active?' is-selected':'')+'" style="--tree-depth:'+depth+'">'+
      (has?'<button class="wb-tree-expander" type="button" data-tree-expand="'+esc(id)+'" aria-label="'+(open?'Collapse':'Expand')+'">'+(open?'▾':'▸')+'</button>':'<span class="wb-tree-spacer"></span>')+
      iconMarkup(node)+'<button class="wb-tree-label" type="button" data-tree-select="'+esc(id)+'">'+esc(node.display_name||id)+'</button></div>'+
      (children?'<div class="wb-tree-children" role="group">'+children+'</div>':'')+'</div>';
  }).join("");
  return render("",0);
}
function makeTree(host,{kind,loadChildren,onOpen,onInspect,onCommand,onSelection}){
  let nodes=[],expanded=new Set(),selected=new Set(),selectionAnchor=null,loading=new Set(),model={};
  const paint=()=>{host.innerHTML=treeMarkup(nodes,expanded,selected,kind==="palette"?($("#paletteSearch")?.value||"").trim():"");};
  const addChildren=(parent,children)=>{const incoming=normalize({nodes:children}).map(n=>({...n,parent_id:n.parent_id??parent}));const ids=new Set(incoming.map(n=>n.node_id));nodes=nodes.filter(n=>!ids.has(n.node_id));nodes.push(...incoming);};
  const refresh=async parent=>{if(!loadChildren||!parent||loading.has(parent))return;loading.add(parent);try{const result=await loadChildren(parent);addChildren(parent,result?.nodes||result||[]);expanded.add(parent)}catch(error){model.onError?.(error)}finally{loading.delete(parent);paint()}};
  host.addEventListener("click",async event=>{
    const expand=event.target.closest("[data-tree-expand]");if(expand){const id=expand.dataset.treeExpand;if(expanded.has(id))expanded.delete(id);else{expanded.add(id);const node=nodes.find(n=>n.node_id===id);if(node?.has_children&&!nodes.some(n=>n.parent_id===id))await refresh(id)}paint();return}
    const select=event.target.closest("[data-tree-select]");if(!select)return;
    const id=select.dataset.treeSelect;const node=nodes.find(n=>n.node_id===id);if(!node)return;
    if(event.shiftKey&&selectionAnchor){const visible=nodes.filter(n=>!n.parent_id||expanded.has(n.parent_id)).map(n=>n.node_id);const a=visible.indexOf(selectionAnchor),b=visible.indexOf(id);if(a>=0&&b>=0){selected.clear();for(const key of visible.slice(Math.min(a,b),Math.max(a,b)+1))selected.add(key)}}else if(event.ctrlKey||event.metaKey){if(selected.has(id))selected.delete(id);else selected.add(id);selectionAnchor=id}else{selected.clear();selected.add(id);selectionAnchor=id}
    onSelection?.(node,[...selected].map(key=>nodes.find(n=>n.node_id===key)).filter(Boolean));paint();
    if(event.detail===2&&capability(node,"open"))onOpen?.(node);
  });
  host.addEventListener("contextmenu",event=>{const row=event.target.closest("[data-node-id]");if(!row)return;const node=nodes.find(n=>n.node_id===row.dataset.nodeId);if(!node)return;event.preventDefault();const actions=(node.commands||[]).filter(a=>a&&a.id&&typeof onCommand==="function");if(!actions.length)return;const menu=document.createElement("div");menu.className="wb-node-context";menu.style.left=event.clientX+"px";menu.style.top=event.clientY+"px";for(const action of actions){const button=document.createElement("button");button.type="button";button.textContent=action.label||action.id;button.addEventListener("click",()=>{menu.remove();onCommand(action.id,node)});menu.append(button)}document.body.append(menu);const close=()=>{menu.remove();document.removeEventListener("pointerdown",close)};setTimeout(()=>document.addEventListener("pointerdown",close,{once:true}),0)});
  const setModel=next=>{model=next||{};nodes=normalize(model);expanded=new Set(model.expanded_ids||[]);selected=new Set(model.selected_ids||(model.selected_id?[model.selected_id]:[]));selectionAnchor=model.selected_id||null;paint()};
  return {setModel,refresh:()=>refresh(model.root_id||nodes.find(n=>!n.parent_id)?.node_id),collapseAll:()=>{expanded.clear();paint()},getSelected:()=>nodes.find(n=>selected.has(n.node_id))||null,getSelectedMany:()=>nodes.filter(n=>selected.has(n.node_id)),getNodes:()=>nodes,select:id=>{selected=new Set([id]);selectionAnchor=id;paint()}};
}
function addPaneButton(toolbar,label,action,title){const b=document.createElement("button");b.type="button";b.textContent=label;b.title=title||label;b.addEventListener("click",action);toolbar.append(b);return b}
export function createNiagaraTrees(api={}){
  const navHost=$("#navigatorTree"),palHost=$("#paletteTree");if(!navHost||!palHost)return null;
  const navToolbar=$(".wb-navigator .wb-pane-toolbar"),palToolbar=$(".wb-palette-toolbar");
  const navSelect=document.createElement("select");navSelect.className="wb-tree-source-select";navSelect.setAttribute("aria-label","Open Navigator tree");navSelect.hidden=true;navToolbar?.prepend(navSelect);
  const palSelect=document.createElement("select");palSelect.className="wb-tree-source-select";palSelect.setAttribute("aria-label","Open Palette");palSelect.hidden=true;palToolbar?.prepend(palSelect);
  const preview=document.createElement("section");preview.className="wb-palette-preview";preview.hidden=true;preview.innerHTML='<div class="wb-preview-heading">Preview</div><div class="wb-preview-content">Select a registered component type to inspect its source descriptor.</div>';$("#paletteContent")?.append(preview);
  const nav=makeTree(navHost,{kind:"navigator",loadChildren:(...a)=>api.loadNavigatorChildren?.(...a),onOpen:(...a)=>api.openNavigatorNode?.(...a),onInspect:(...a)=>api.inspectNavigatorNode?.(...a),onCommand:(...a)=>api.runNavigatorCommand?.(...a),onSelection:(...a)=>api.navigatorSelection?.(...a)});
  const palette=makeTree(palHost,{kind:"palette",loadChildren:(...a)=>api.loadPaletteChildren?.(...a),onOpen:(...a)=>api.openPaletteItem?.(...a),onCommand:(...a)=>api.runPaletteCommand?.(...a),onSelection:item=>{api.paletteSelection?.(item);const content=$(".wb-preview-content",preview);if(content)content.textContent=item?.description||item?.niagara_component_type_id||item?.display_name||"No preview metadata";}});
  const sources=(select,items,active,onChange)=>{select.replaceChildren();for(const item of items||[]){const option=document.createElement("option");option.value=item.id;option.textContent=item.display_name||item.name||item.id;option.selected=item.id===active;select.append(option)}select.hidden=!items?.length;select.onchange=()=>onChange?.(select.value)};
  addPaneButton(navToolbar,"↻",()=>nav.refresh(),"Refresh current Navigator root");
  addPaneButton(navToolbar,"⊟",()=>nav.collapseAll(),"Collapse all Navigator nodes");
  addPaneButton(palToolbar,"Preview",()=>{preview.hidden=!preview.hidden},"Toggle component preview");
  const search=$("#paletteSearch");search?.addEventListener("input",()=>palette.setModel(paletteModel));
  let paletteModel={};
  window.addEventListener("niagara:navigator-model",e=>{const m=e.detail||{};nav.setModel(m);sources(navSelect,m.roots,m.active_root_id,id=>api.openNavigatorRoot?.(id))});
  window.addEventListener("niagara:palette-model",e=>{paletteModel=e.detail||{};palette.setModel(paletteModel);sources(palSelect,paletteModel.palettes,paletteModel.active_palette_id,id=>api.openPalette?.(id))});
  window.NiagaraWorkbenchTrees={setApi:next=>Object.assign(api,next||{}),setNavigatorModel:m=>nav.setModel(m),setPaletteModel:m=>{paletteModel=m||{};palette.setModel(paletteModel)},refreshNavigator:()=>nav.refresh(),collapseNavigator:()=>nav.collapseAll(),selectedNavigator:()=>nav.getSelected(),selectedNavigators:()=>nav.getSelectedMany(),selectedPalette:()=>palette.getSelected()};
  return window.NiagaraWorkbenchTrees;
}
