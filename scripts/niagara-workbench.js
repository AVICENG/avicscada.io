(()=>{'use strict';
const $=s=>document.querySelector(s), $$=s=>[...document.querySelectorAll(s)];
const treeData=[]; // The Niagara tree is populated only from a live Station navigation model.
const iconFiles={folder:'folder',deviceNetwork:'deviceNetwork',device:'device',pointFolder:'pointFolder',history:'history',alarm:'alarm',platform:'platform',host:'host',workbench:'workbench'};
const menuItems={
 file:['Open Ord…','Open File…','Open Directory…','Open Query…','Find Stations…','—','New Window','New Tab','Close Tab','Close Other Tabs','Next Tab','Previous Tab','—','Save','Save All','Save BOG','BOG Protection','—','Export…','—','Back','Forward','Up One Level','—','Recent ORDs','Home','Refresh','Refresh Tabs','Session Info','—','Log Off','Close','Exit'],
 edit:['Cut','Copy','Paste','Paste Special…','Duplicate','Delete','Rename','—','Undo','Redo'],
 search:['Find…','Find Previous','Find Next','Replace…','Go To…','Go To File…','Find Files…','Replace in Files…','—','Previous Console Entry','Next Console Entry'],
 bookmarks:['Add Bookmark','Open Bookmark','Manage Bookmarks…'],
 tools:['Options…'],
 window:['Sidebars ▸','Use Nav File in Path Bar','Active Plugin','—','Hide Console','Console','Kill Console'],
 help:['Help Contents','Help on View','Guide on Target','Find BajaDoc…','—','About AVIC Workbench']
};
function log(message){const row=document.createElement('div'),time=document.createElement('time'),span=document.createElement('span');time.textContent=new Date().toLocaleTimeString();span.textContent=message;row.append(time,span);$('#console-output').append(row);$('#console-output').scrollTop=$('#console-output').scrollHeight}
function setStatus(message){$('#status-message').textContent=message}
const navigatorModel=window.AvicNiagara2Model.createNavigatorState();
function renderTree(){
 const host=$('#station-tree');host.replaceChildren();
 if(!navigatorModel.rootNodeId)return;
 const root=navigatorModel.nodes[navigatorModel.rootNodeId];
 if(root)renderNode(root,host,0,new Set());
}
function renderNode(node,parent,depth,ancestors){
 if(ancestors.has(node.id))return;
 const chain=new Set(ancestors);chain.add(node.id);
 const row=document.createElement('div');row.className='tree-row';row.dataset.id=node.id;
 row.style.paddingLeft=(8+depth*16)+'px';row.setAttribute('role','treeitem');
 row.setAttribute('aria-selected',String(navigatorModel.selectedNodeIds.includes(node.id)));
 row.setAttribute('aria-expanded',String(navigatorModel.expandedNodeIds.includes(node.id)));
 const toggle=document.createElement('button');toggle.className='tree-toggle';
 toggle.textContent=node.hasChildren?(navigatorModel.expandedNodeIds.includes(node.id)?'▾':'▸'):'';
 toggle.setAttribute('aria-label',node.hasChildren?(navigatorModel.expandedNodeIds.includes(node.id)?'Collapse '+node.label:'Expand '+node.label):'');
 toggle.disabled=!node.hasChildren;
 const icon=document.createElement('span');icon.className='tree-icon';
 const iconName=iconFiles[node.icon]||iconFiles[node.type]||null;
 if(iconName){const image=document.createElement('img');image.src='./assets/niagara/icons/x16/'+iconName+'.png';image.alt='';icon.append(image)}
 else if(node.icon){icon.textContent=node.icon}
 const label=document.createElement('span');label.className='tree-label';label.textContent=node.label;
 row.append(toggle,icon,label);parent.append(row);
 let childBox=null;
 if(node.hasChildren){
  childBox=document.createElement('div');childBox.className='tree-children';
  childBox.hidden=!navigatorModel.expandedNodeIds.includes(node.id);parent.append(childBox);
  node.childIds.forEach(id=>{const child=navigatorModel.nodes[id];if(child)renderNode(child,childBox,depth+1,chain)});
  toggle.addEventListener('click',event=>{
   event.stopPropagation();
   const expanded=!navigatorModel.expandedNodeIds.includes(node.id);
   window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,node.id,expanded);
   if(expanded&&!node.childrenLoaded)host.dispatchEvent(new CustomEvent('avic:navigator-children-needed',{detail:{nodeId:node.id,ord:node.ord}}));
   renderTree();
  });
 }
 row.addEventListener('click',()=>selectNode(node));
}
function selectNode(node){
 window.AvicNiagara2Model.setNavigatorSelection(navigatorModel,[node.id]);
 renderTree();
 $('#current-path').textContent=node.ord||node.label;
 setStatus(node.label);
 log('Selected '+node.label);
}
function applyNavigatorSnapshot(snapshot){
 if(!snapshot||!snapshot.root||!Array.isArray(snapshot.nodes))throw new TypeError('Navigator snapshot requires root and nodes');
 window.AvicNiagara2Model.resetNavigatorSession(navigatorModel);
 const root=window.AvicNiagara2Model.validateNode(snapshot.root);
 window.AvicNiagara2Model.setNavigatorRoot(navigatorModel,root);
 snapshot.nodes.forEach(node=>window.AvicNiagara2Model.upsertNavigatorNode(navigatorModel,node));
 snapshot.nodes.forEach(node=>{
  if(node.parentId)window.AvicNiagara2Model.attachChild
   ?window.AvicNiagara2Model.attachChild(navigatorModel,node.parentId,node.id,node.index)
   :null;
 });
 renderTree();
}
function applyNavigatorEvent(event){
 if(!event||typeof event.kind!=='string')throw new TypeError('Navigator event requires a kind');
 const model=window.AvicNiagara2Model;
 switch(event.kind){
  case'added':model.addNavigatorNode(navigatorModel,event.parentId||null,event.node,event.index);break;
  case'removed':model.removeNavigatorNode(navigatorModel,event.nodeId);break;
  case'renamed':model.renameNavigatorNode(navigatorModel,event.nodeId,event.label);break;
  case'reordered':model.reorderNavigatorNode(navigatorModel,event.nodeId,event.parentId||null,event.index);break;
  case'replaced':model.replaceNavigatorNode(navigatorModel,event.nodeId,event.node);break;
  case'children-loaded':model.markNavigatorChildrenLoaded(navigatorModel,event.nodeId,event.children);break;
  default:throw new TypeError('Unsupported normalized Navigator event: '+event.kind);
 }
 renderTree();
}
window.AvicWorkbenchNavigator=Object.freeze({
 applySnapshot:applyNavigatorSnapshot,applyEvent:applyNavigatorEvent,
 reset(){window.AvicNiagara2Model.resetNavigatorSession(navigatorModel);renderTree();},
 getSelection(){return navigatorModel.selectedNodeIds.map(id=>navigatorModel.nodes[id]).filter(Boolean);},
 getNodeByOrd(ord){return window.AvicNiagara2Model.lookupNavigatorOrd(navigatorModel,ord);}
});
function activateTab(id){$$('.work-tab').forEach(t=>t.classList.toggle('active',t.dataset.tab===id));const row=$('.tree-row[data-id="'+id+'"]');if(row)$('#current-path').textContent=row.querySelector('.tree-label').textContent}
function escapeHtml(s){return String(s).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]))}
function showHome(){$('#view-host').replaceChildren();$('#current-path').textContent='';$('#tab-strip').replaceChildren();setStatus('Not connected');}\nrenderTree();\nshowHome();

function expandAll(open){Object.values(navigatorModel.nodes).forEach(node=>{if(node.hasChildren)window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,node.id,open)});renderTree();}
function showMenu(name,anchor){const popup=$('#menu-popup');if(!popup.hidden&&anchor.getAttribute('aria-expanded')==='true'){popup.hidden=true;$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'));return}popup.innerHTML='';(menuItems[name]||[]).forEach(label=>{if(label==='—'){const d=document.createElement('div');d.className='menu-divider';popup.append(d);return}const b=document.createElement('button');b.textContent=label;b.addEventListener('click',()=>{popup.hidden=true;action(label.toLowerCase().replace(/…/g,''))});popup.append(b)});popup.style.left=anchor.offsetLeft+'px';popup.hidden=false;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded',String(b===anchor)))}
function action(name){switch(name){case'console':case'hide console':$('#console-pane').hidden=!$('#console-pane').hidden;$('#console-splitter').hidden=$('#console-pane').hidden;break;case'navigator':$('#navigator').hidden=!$('#navigator').hidden;$('#nav-splitter').hidden=$('#navigator').hidden;break;case'collapse all':case'collapse-tree':expandAll(false);break;case'expand all':case'expand-tree':expandAll(true);break;case'refresh':case'refresh tabs':log('Refresh requested for the active Workbench view.');break;case'clear console':$('#console-output').innerHTML='';break;case'previous console entry':case'next console entry':case'kill console':log('Console command selected: '+name);break;case'open config':{const r=$('.tree-row[data-id="config"]');if(r)r.click();break}default:log('Workbench command selected: '+name)}setStatus(name)}
$$('.menu-trigger').forEach(b=>b.addEventListener('click',()=>showMenu(b.dataset.menu,b)));
document.addEventListener('click',e=>{if(!e.target.closest('.menu-bar')){$('#menu-popup').hidden=true;$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'))}});\ndocument.addEventListener('keydown',e=>{if(e.key==='Escape'){$('#menu-popup').hidden=true;$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'))}});
document.addEventListener('click',e=>{const b=e.target.closest('[data-action]');if(b)action(b.dataset.action)});
$('#menu-bar-profile-quick-search').addEventListener('input',e=>{const q=e.target.value.toLowerCase();$$('.tree-row').forEach(r=>{r.hidden=q&&!r.textContent.toLowerCase().includes(q)})});
$('.nav-tab').forEach(b=>b.addEventListener('click',()=>{$('.nav-tab').forEach(x=>x.classList.toggle('active',x===b));log('Navigator view: '+b.textContent)}));
function resize(splitter,orientation,apply){let start=0,base=0;splitter.addEventListener('pointerdown',e=>{start=orientation==='x'?e.clientX:e.clientY;base=orientation==='x'?$('#navigator').getBoundingClientRect().width:$('#console-pane').getBoundingClientRect().height;splitter.setPointerCapture(e.pointerId)});splitter.addEventListener('pointermove',e=>{if(!splitter.hasPointerCapture(e.pointerId))return;apply(base+(orientation==='x'?e.clientX-start:start-e.clientY))});splitter.addEventListener('pointerup',e=>{if(splitter.hasPointerCapture(e.pointerId))splitter.releasePointerCapture(e.pointerId)})}
resize($('#nav-splitter'),'x',v=>$('#navigator').style.width=Math.max(170,Math.min(innerWidth*.48,v))+'px');resize($('#console-splitter'),'y',v=>$('#console-pane').style.height=Math.max(65,Math.min(innerHeight*.55,v))+'px');
setStatus('Not connected');
})();