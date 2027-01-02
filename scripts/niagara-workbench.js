(()=>{'use strict';
const $=s=>document.querySelector(s), $$=s=>[...document.querySelectorAll(s)];
const iconFiles={folder:'folder',deviceNetwork:'deviceNetwork',device:'device',pointFolder:'pointFolder',history:'history',alarm:'alarm',platform:'platform',host:'host',workbench:'workbench'};
const menuItems={
 file:[],edit:[
  {id:'cut',label:'Cut'},{id:'copy',label:'Copy'},{id:'paste',label:'Paste'},
  {id:'pasteSpecial',label:'Paste Special…'},{id:'duplicate',label:'Duplicate'},
  {id:'delete',label:'Delete'},{id:'rename',label:'Rename'},null,
  {id:'undo',label:'Undo'},{id:'redo',label:'Redo'}
 ],search:[
  {id:'find',label:'Find…'},{id:'findPrev',label:'Find Previous'},
  {id:'findNext',label:'Find Next'},{id:'replace',label:'Replace…'},
  {id:'goto',label:'Go To…'},null,{id:'gotoFile',label:'Go To File…'},
  {id:'findFiles',label:'Find Files…'},{id:'replaceInFiles',label:'Replace in Files…'},
  null,{id:'consolePrev',label:'Previous Console Entry'},
  {id:'consoleNext',label:'Next Console Entry'}
 ],bookmarks:[],tools:[],window:[],help:[
  {id:'contents',label:'Help Contents'},null,
  {id:'onView',label:'Help on View'},{id:'guideOnTarget',label:'Guide on Target'},
  {id:'bajadocOnTarget',label:'BajaDoc on Target'},null,
  {id:'findBajadoc',label:'Find BajaDoc…'},null,
  {id:'about',label:'About Workbench'}
 ]};
const menuProfile={
 kiosk:false,isFips:false,canHyperlinkFox:false,hasSideBar:false,
 sidebars:[],tools:[],connectionCommands:[],bookmarkItems:[],bookmarkHasTarget:false,bookmarkTabCount:0
};
function menuCommand(id,label,extra={}){
 return {id,label,...extra};
}
function rebuildSourceMenus(){
 const openItems=[
  menuCommand('openOrd','ORD'),
  menuCommand('openFile','File'),
  menuCommand('openDir','Directory')
 ];
 if(menuProfile.canHyperlinkFox)openItems.push(menuCommand('openQuery','Query'));
 if(menuProfile.canHyperlinkFox){
  openItems.push(null,...menuProfile.connectionCommands.map(x=>menuCommand(x.id,x.label,{enabled:x.enabled!==false,icon:x.icon||null})));
  openItems.push(null,menuCommand('findStations','Find Stations…'));
 }
 const file=[
  menuCommand('open','Open',{icon:'open',children:openItems}),null
 ];
 if(!menuProfile.kiosk)file.push(menuCommand('newWindow','New Window'));
 file.push(
  menuCommand('newTab','New Tab'),menuCommand('closeTab','Close Tab'),
  menuCommand('closeOtherTabs','Close Other Tabs'),menuCommand('nextTab','Next Tab'),
  menuCommand('prevTab','Previous Tab'),null,
  menuCommand('save','Save'),menuCommand('saveAll','Save All'),
  menuCommand('saveBog','Save BOG'),menuCommand('bogProtection','BOG Protection'),null,
  menuCommand('export','Export…'),null,
  menuCommand('back','Back'),menuCommand('forward','Forward'),
  menuCommand('upLevel','Up One Level'),null,
  menuCommand('recentOrds','Recent ORDs'),menuCommand('home','Home'),
  menuCommand('refresh','Refresh'),menuCommand('refreshTabs','Refresh Tabs'),
  menuCommand('sessionInfo','Session Info'),null
 );
 if(menuProfile.isFips)file.push(menuCommand('nonFipsRestart','Restart without FIPS'));
 else file.push(menuCommand('fipsRestart','Restart with FIPS'));
 file.push(menuCommand('logoff','Log Off'));
 if(!menuProfile.kiosk)file.push(menuCommand('close','Close'),menuCommand('exit','Exit'));
 menuItems.file=file;
 const fromProfileItem=item=>item===null?null:menuCommand(item.id,item.label,{
  enabled:item.enabled!==false,icon:item.icon||null,shortcut:item.shortcut||null,
  children:Array.isArray(item.children)?item.children.map(fromProfileItem):null
 });
 menuItems.bookmarks=[
  menuCommand('addBookmark','Add to Bookmarks',{enabled:menuProfile.bookmarkHasTarget,icon:'bookmarkAdd'}),
  menuCommand('bookmarkAllTabs','Bookmark All Tabs',{enabled:menuProfile.bookmarkTabCount>1,icon:'newTab'}),
  menuCommand('manageBookmarks','Manage Bookmarks',{icon:'bookmark'}),
  null,
  ...menuProfile.bookmarkItems.map(fromProfileItem)
 ];
 menuItems.tools=[menuCommand('options','Options…')];
 if(menuProfile.tools.length)menuItems.tools.push(null,...menuProfile.tools.map(x=>menuCommand(x.id,x.label,{enabled:x.enabled!==false,icon:x.icon||null})));
 menuItems.window=[];
 if(menuProfile.hasSideBar){
  menuItems.window.push(menuCommand('sidebars','Sidebars',{children:menuProfile.sidebars.map(x=>menuCommand(x.id,x.label,{enabled:x.enabled!==false,icon:x.icon||null}))}),null);
 }
 menuItems.window.push(
  menuCommand('pathBarUsesNavFile','Path Bar Uses Nav File'),
  menuCommand('activePlugin','Active Plugin'),null,
  menuCommand('hideConsole','Hide Console'),menuCommand('console','Console'),
  menuCommand('consoleKill','Kill Console')
 );
}
rebuildSourceMenus();
function appendConsoleLine(message,kind='output'){
 const row=document.createElement('div');row.className='console-line console-'+kind;
 const time=document.createElement('time'),span=document.createElement('span');
 time.textContent=new Date().toLocaleTimeString();span.textContent=String(message);
 row.append(time,span);$('#console-output').append(row);$('#console-output').scrollTop=$('#console-output').scrollHeight;
 return row;
}
function log(message){return appendConsoleLine(message,'system')}
const consoleHistory=[];let consoleHistoryIndex=0,consoleBusy=false;
const consoleEntry=$('#console-entry'),consoleCommand=$('#console-command');
function submitConsoleCommand(command){
 const value=String(command??'').trim();if(!value||consoleBusy)return false;
 const duplicate=consoleHistory.indexOf(value);if(duplicate>=0)consoleHistory.splice(duplicate,1);
 consoleHistory.push(value);if(consoleHistory.length>100)consoleHistory.shift();consoleHistoryIndex=consoleHistory.length;
 appendConsoleLine('› '+value,'command');consoleCommand.value='';
 document.dispatchEvent(new CustomEvent('avic:console-exec',{detail:{command:value,history:[...consoleHistory]}}));
 return true;
}
consoleEntry.addEventListener('submit',event=>{event.preventDefault();submitConsoleCommand(consoleCommand.value)});
consoleCommand.addEventListener('keydown',event=>{
 if(event.key==='ArrowUp'){event.preventDefault();if(consoleHistory.length){consoleHistoryIndex=Math.max(0,consoleHistoryIndex-1);consoleCommand.value=consoleHistory[consoleHistoryIndex]||'';}}
 if(event.key==='ArrowDown'){event.preventDefault();if(consoleHistoryIndex<consoleHistory.length)consoleHistoryIndex++;consoleCommand.value=consoleHistory[consoleHistoryIndex]||'';}
});

function setStatus(message){$('#status-message').textContent=message}
const navigatorModel=window.AvicNiagara2Model.createNavigatorState();
function renderTree(){
 const host=$('#station-tree');host.setAttribute('aria-multiselectable','true');host.replaceChildren();
 if(!navigatorModel.rootNodeId)return;
 const root=navigatorModel.nodes[navigatorModel.rootNodeId];
 if(root)renderNode(root,host,0,new Set());
}
function renderNode(node,parent,depth,ancestors){
 if(ancestors.has(node.id))return;
 const chain=new Set(ancestors);chain.add(node.id);
 const row=document.createElement('div');row.className='tree-row'+(node.pendingMove?' is-pending-move':'')+(node.dragOver?' is-drag-over':'');row.dataset.id=node.id;
 row.style.paddingLeft=(8+depth*16)+'px';row.setAttribute('role','treeitem');row.tabIndex=navigatorModel.selectedNodeIds.includes(node.id)?0:-1;
 row.setAttribute('aria-level',String(depth+1));
 row.setAttribute('aria-selected',String(navigatorModel.selectedNodeIds.includes(node.id)));
 row.setAttribute('aria-expanded',String(navigatorModel.expandedNodeIds.includes(node.id)));
 const toggle=document.createElement('button');toggle.className='tree-toggle';
 if(node.hasChildren){const arrow=document.createElement('img');arrow.src=navigatorModel.expandedNodeIds.includes(node.id)?'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAMAAAC67D+PAAAANlBMVEUAAACnp6epqam2trapqampqamqqqqoqKizs7Opqampqammpqaqqqqqqqqpqampqamqqqqpqanb7ebRAAAAEXRSTlMAGtYHw7e83Qq6shS2EsrNCZ6v9DYAAAAxSURBVAgddcFJDgAQEATAto9d//+zRMSJKryFC5FHgSRubQAmcukVi3hSZ2zirMLPBIXfAjWo+Sh1AAAAAElFTkSuQmCC':'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAMAAAC67D+PAAAANlBMVEUAAACpqamqqqqmpqapqamnp6epqamoqKizs7Opqamqqqqpqamqqqqpqam2trapqamqqqqpqaku2I5mAAAAEXRSTlMA1rwUwxq33Qq6Esq2sgfNCZ6v9DYAAAA0SURBVAjXY2BgYOcRYIACdkFuLjhTkJ8ZzhRkZIUzBVkQTDY4k4kDxuTkgGnj5YMZBhUDAHvMAjUhEkJnAAAAAElFTkSuQmCC';arrow.alt='';arrow.draggable=false;toggle.append(arrow);}
 toggle.setAttribute('aria-label',node.hasChildren?(navigatorModel.expandedNodeIds.includes(node.id)?'Collapse '+node.label:'Expand '+node.label):'');
 toggle.disabled=!node.hasChildren;
 const icon=document.createElement('span');icon.className='tree-icon';
 const suppliedIcon=typeof node.icon==='string'?node.icon:(typeof node.type==='string'?node.type:'');
 const iconName=iconFiles[suppliedIcon]||(/^[A-Za-z0-9_-]+$/.test(suppliedIcon)?suppliedIcon:null);
 const moduleIcon=typeof node.icon==='string'&&node.icon.startsWith('module://')
  ? './assets/niagara/icons/'+node.icon.slice('module://'.length)
  : null;
 const iconSrc=moduleIcon||(iconName?'./assets/niagara/icons/x16/'+iconName+'.png':null);
 if(iconSrc){const image=document.createElement('img');image.src=iconSrc;image.alt='';image.onerror=()=>{image.remove();row.dataset.iconMissing='true'};icon.append(image)}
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
   if(expanded)requestNavigatorChildren(node);
   renderTree();
  });
 }
 row.addEventListener('click',event=>selectNode(node,event));
 row.addEventListener('dblclick',()=>activateNavigatorNode(node,'double-click'));
 row.addEventListener('contextmenu',event=>{
  event.preventDefault();
  if(!navigatorModel.selectedNodeIds.includes(node.id))selectNode(node,event);
  document.dispatchEvent(new CustomEvent('avic:navigator-context',{detail:{
   nodeId:node.id,ord:node.ord,selectedIds:[...navigatorModel.selectedNodeIds],readOnly:navigatorModel.readOnly,
   x:event.clientX,y:event.clientY,selectedNodes:navigatorModel.selectedNodeIds.map(id=>navigatorModel.nodes[id]).filter(Boolean)
  }}));
 });
}
/* BPathBar port: ordered path agents preserve Niagara path kind, label and ORD.
   Navigation is emitted to the Station adapter; the browser never fabricates an ORD. */
let activePath=[];
function emitPathCommand(segment,source,event){
 if(!segment||segment.enabled===false||!segment.ord)return false;
 const mode=event&&event.ctrlKey?'newTab':segment.commandMode;
 document.dispatchEvent(new CustomEvent('avic:path-navigate',{detail:{
  segment,index:activePath.indexOf(segment),path:activePath.slice(0,activePath.indexOf(segment)+1),
  ord:segment.ord,mode,source:source||'pathbar'
 }}));
 return true;
}
let pathMenuDismissHandler=null;
function closePathMenu(){
 const menu=$('#pathbar-menu');if(menu)menu.remove();
 if(pathMenuDismissHandler){document.removeEventListener('pointerdown',pathMenuDismissHandler,true);pathMenuDismissHandler=null;}
}
function renderPathMenu(segment,anchor){
 closePathMenu();
 const items=segment.menuItems||[],groups=segment.menuGroups||[];
 if(!items.length&&!groups.length){
  document.dispatchEvent(new CustomEvent('avic:path-menu-needed',{detail:{
   agentId:segment.agentId,navId:segment.navId,menuKind:segment.menuKind,ord:segment.ord
  }}));
  return false;
 }
 const menu=document.createElement('div');menu.id='pathbar-menu';menu.className='pathbar-menu';menu.setAttribute('role','menu');
 const addItem=(item,parent)=>{
  const button=document.createElement('button');button.type='button';button.className='pathbar-menu-item';
  button.setAttribute('role','menuitem');button.disabled=item.enabled===false;
  if(item.icon){const icon=document.createElement('span');icon.className='pathbar-menu-icon';icon.textContent=item.icon;button.append(icon)}
  const label=document.createElement('span');label.textContent=item.label;button.append(label);
  button.addEventListener('click',()=>{
   closePathMenu();
   if(item.kind==='hyperlink'&&item.ord){
    document.dispatchEvent(new CustomEvent('avic:path-navigate',{detail:{ord:item.ord,mode:'replace',source:'pathbar-menu',item,agentId:segment.agentId}}));
   }else{
    document.dispatchEvent(new CustomEvent('avic:path-menu-command',{detail:{
     agentId:segment.agentId,menuKind:segment.menuKind,item,ord:item.ord,kind:item.kind
    }}));
   }
  });
  parent.append(button);
 };
 items.slice(0,30).forEach(item=>addItem(item,menu));
 groups.forEach(group=>{
  const section=document.createElement('section');section.className='pathbar-menu-group';
  const heading=document.createElement('div');heading.className='pathbar-menu-group-title';heading.textContent=group.label;section.append(heading);
  group.items.slice(0,30).forEach(item=>addItem(item,section));menu.append(section);
 });
 document.body.append(menu);
 const rect=anchor.getBoundingClientRect();menu.style.left=Math.max(4,Math.min(rect.left,innerWidth-menu.offsetWidth-4))+'px';
 menu.style.top=Math.min(innerHeight-menu.offsetHeight-4,rect.bottom)+'px';
 pathMenuDismissHandler=event=>{if(!menu.contains(event.target)&&event.target!==anchor)closePathMenu()};
 queueMicrotask(()=>{if(pathMenuDismissHandler)document.addEventListener('pointerdown',pathMenuDismissHandler,true)});
 return true;
}
function renderPathBar(path,options={}){
 const host=$('#current-path');host.replaceChildren();
 const viewHost=$('#path-view');if(viewHost)viewHost.replaceChildren();
 activePath=window.AvicNiagara2Model.validatePath(path);
 const showError=options.targetReady===false||options.agentsReady===false||(options.agentsReady===true&&activePath.length===0);
 if(showError){
  const error=document.createElement('span');error.className='pathbar-error';
  error.textContent=options.ord||activePath.at(-1)?.ord||'';
  error.title='Niagara ORD could not be resolved';
  host.append(error);host.setAttribute('aria-label','Path resolution error');return;
 }
 activePath.forEach((segment,index)=>{
  if(segment.withinRoot===false||segment.isSession) return;
  if(index){const separator=document.createElement('span');separator.className='path-sep';separator.textContent='›';host.append(separator)}
  const wrapper=document.createElement('span');wrapper.className='path-agent';
  const button=document.createElement('button');button.type='button';
  button.className='path-segment'+(segment.enabled===false?' disabled':'');
  button.textContent=segment.label;button.title=segment.ord||segment.label;
  button.dataset.pathIndex=String(index);button.disabled=segment.enabled===false&&!segment.menuKind;
  if(segment.icon){const icon=document.createElement('span');icon.className='path-agent-icon';icon.textContent=segment.icon;button.prepend(icon)}
  if(segment.hasCommand&&segment.ord){
   button.addEventListener('click',event=>emitPathCommand(segment,'pathbar',event));
  }else if(!segment.menuKind&&segment.ord&&segment.enabled!==false){
   button.addEventListener('click',event=>emitPathCommand(segment,'pathbar',event));
  }else if(!segment.menuKind){
   button.disabled=true;
  }
  wrapper.append(button);
  if(segment.menuKind||segment.pinArrow){
   const arrow=document.createElement('button');arrow.type='button';arrow.className='path-agent-menu';
   arrow.textContent='▾';arrow.title='Open '+segment.menuKind+' menu';arrow.setAttribute('aria-label',arrow.title);
   arrow.addEventListener('click',event=>{event.stopPropagation();renderPathMenu(segment,arrow)});
   wrapper.append(arrow);
  }
  host.append(wrapper);
 });
 host.setAttribute('aria-label',activePath.length?'Current Niagara navigation path':'No active navigation path');
 if(viewHost&&options.view){
  const view=options.view,button=document.createElement('button');button.type='button';button.className='path-view-button';
  if(view.icon){const icon=document.createElement('span');icon.className='path-agent-icon';icon.textContent=view.icon;button.append(icon)}
  const label=document.createElement('span');label.textContent=view.label||'';button.append(label);
  if(options.showViewMenu!==false){
   const arrow=document.createElement('span');arrow.className='path-view-arrow';arrow.textContent='▾';button.append(arrow);
   button.addEventListener('click',()=>renderPathMenu({agentId:view.agentId||null,navId:view.navId||null,menuKind:'view',menuItems:view.menuItems||[],menuGroups:view.menuGroups||[]},button));
  }else button.disabled=true;
  viewHost.append(button);
 }
}
document.addEventListener('avic:pathbar-update',event=>{
 const detail=event.detail||{};
 if(!Array.isArray(detail.agents)){renderPathBar([], {agentsReady:false,ord:detail.ord});return;}
 const agents=detail.agents.map((agent,index)=>({...agent,
  withinRoot:agent.withinRoot!==false,
  isSession:agent.isSession===true,
  menuKind:agent.menuKind||((agent.isRoot&&agent.rootKind==='host')?'host':null)
 }));
 const view=detail.view||null;
 renderPathBar(agents,{targetReady:detail.targetReady!==false,agentsReady:true,ord:detail.ord,view,showViewMenu:detail.showViewMenu!==false});
});
const recentPathOrds=[];
const MAX_WB_HISTORY=50;
function historyForTab(tab){if(!tab)return null;if(!tab.history)tab.history={entries:[],current:-1};return tab.history;}
function appendTabHistory(tab,ord){
 const history=historyForTab(tab);if(!history||typeof ord!=='string'||!ord)return false;
 const current=history.entries[history.current];if(current===ord)return false;
 history.entries=history.entries.slice(0,history.current+1);history.entries.push(ord);
 if(history.entries.length>MAX_WB_HISTORY)history.entries.shift();
 history.current=history.entries.length-1;
 const recentIndex=recentPathOrds.indexOf(ord);if(recentIndex>=0)recentPathOrds.splice(recentIndex,1);
 recentPathOrds.unshift(ord);if(recentPathOrds.length>MAX_WB_HISTORY)recentPathOrds.pop();
 renderPathSuggestions(pathInput?.value||'');
 document.dispatchEvent(new CustomEvent('avic:path-history-changed',{detail:{tabId:tab.id,canBack:history.current>0,canForward:history.current<history.entries.length-1,ord}}));
 return true;
}
function moveTabHistory(direction){
 const tab=activeViewTabId?viewTabs.get(activeViewTabId):null,history=historyForTab(tab);if(!history)return false;
 const next=history.current+direction;if(next<0||next>=history.entries.length)return false;
 history.current=next;const ord=history.entries[next];
 document.dispatchEvent(new CustomEvent('avic:path-history-navigate',{detail:{tabId:tab.id,ord,direction}}));
 document.dispatchEvent(new CustomEvent('avic:path-history-changed',{detail:{tabId:tab.id,canBack:history.current>0,canForward:history.current<history.entries.length-1,ord}}));
 return true;
}
function renderPathSuggestions(prefix=''){
 const list=$('#path-ord-history');if(!list)return;
 const q=prefix.toLowerCase();list.replaceChildren();
 if(prefix){const current=document.createElement('option');current.value=prefix;list.append(current)}
 recentPathOrds.filter(ord=>ord.toLowerCase().includes(q)&&ord!==prefix).slice(0,10).forEach(ord=>{
  const option=document.createElement('option');option.value=ord;list.append(option);
 });
}
function normalizeNiagaraPathEntry(value){
 let ord=value;
 if(!/.*:.*/.test(ord)){
  ord='http://'+ord;
  if(!(/.*\..*/.test(ord)||/^https?:\/\/localhost$/i.test(ord)))ord+='.com';
 }
 return ord;
}

function setPathFromOrd(ord,options={}){
 if(typeof ord!=='string'||!ord.trim())throw new TypeError('ORD must be a non-empty string');
 const value=options.raw===true?ord.trim():normalizeNiagaraPathEntry(ord.trim());
 if(activeViewTabId)appendTabHistory(viewTabs.get(activeViewTabId),value);
 else{const recentIndex=recentPathOrds.indexOf(value);if(recentIndex>=0)recentPathOrds.splice(recentIndex,1);recentPathOrds.unshift(value);if(recentPathOrds.length>MAX_WB_HISTORY)recentPathOrds.pop();}
 document.dispatchEvent(new CustomEvent('avic:path-ord-submit',{detail:{ord:value,source:'pathbar'}}));
 return value;
}
window.AvicWorkbenchPathBar=Object.freeze({
 update(agents,options={}){if(!Array.isArray(agents))throw new TypeError('Path agents must be an array');renderPathBar(agents,options);return activePath.length;},
 submit:setPathFromOrd,
 enterEdit:enterPathEdit,
 exitEdit:exitPathEdit,
 getAgents(){return activePath.map(agent=>agent)},
 closeMenu:closePathMenu
});
const pathEdit=$('#path-edit'),pathInput=$('#path-ord-input');
function enterPathEdit(){
 pathEdit.hidden=false;pathInput.value=activePath.at(-1)?.ord||(activeViewTabId?viewTabs.get(activeViewTabId)?.ord:'')||'';
 pathInput.focus();pathInput.select();
}
function exitPathEdit(){pathEdit.hidden=true;$('#current-path').querySelector('.path-segment')?.focus();}
pathEdit.addEventListener('submit',event=>{
 event.preventDefault();if(!pathInput.value.trim())return;
 setPathFromOrd(pathInput.value);pathEdit.hidden=true;
});
pathInput.addEventListener('input',()=>renderPathSuggestions(pathInput.value));
pathInput.addEventListener('focus',()=>renderPathSuggestions(pathInput.value));
pathInput.addEventListener('keydown',event=>{
 if(event.key==='Escape'){event.preventDefault();pathEdit.hidden=true;}
 if(event.key==='ArrowDown'&&recentPathOrds.length){
  const current=recentPathOrds.indexOf(pathInput.value.trim());
  pathInput.value=recentPathOrds[Math.min(recentPathOrds.length-1,current+1)]||recentPathOrds[0];
 }
 if(event.key==='ArrowUp'&&recentPathOrds.length){
  const current=recentPathOrds.indexOf(pathInput.value.trim());
  pathInput.value=recentPathOrds[Math.max(0,current<0?0:current-1)];
 }
});

/* NavTreeController.doSelectAction(): open the selected node by ORD.
   Niagara expands the node before handing its ORD to BWbShell.hyperlink(). */
function activateNavigatorNode(node,source){
 if(!node||typeof node.id!=='string')return false;
 if(node.hasChildren){
  window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,node.id,true);
  requestNavigatorChildren(node);
  renderTree();
 }
 if(typeof node.ord==='string'&&node.ord){
  document.dispatchEvent(new CustomEvent('avic:navigator-activate',{detail:{
   nodeId:node.id,ord:node.ord,source:source||'select-action',
   sessionGeneration:navigatorModel.sessionGeneration
  }}));
  return true;
 }
 return false;
}
function requestNavigatorChildren(node){
 if(!node||!node.hasChildren||node.childrenLoaded)return false;
 document.dispatchEvent(new CustomEvent('avic:navigator-children-needed',{detail:{nodeId:node.id,ord:node.ord}}));
 return true;
}
let selectionAnchorId=null;
function visibleNavigatorRows(){
 return $$('[role="treeitem"]').filter(row=>!row.closest('.tree-children[hidden]'));
}
function selectNode(node,event){
 const rows=visibleNavigatorRows(),clicked=rows.findIndex(row=>row.dataset.id===node.id);
 const modifiers=event||{};
 let ids=[...navigatorModel.selectedNodeIds];
 if(modifiers.shiftKey&&selectionAnchorId){
  const anchor=rows.findIndex(row=>row.dataset.id===selectionAnchorId);
  if(anchor>=0&&clicked>=0){
   const range=rows.slice(Math.min(anchor,clicked),Math.max(anchor,clicked)+1).map(row=>row.dataset.id);
   ids=modifiers.ctrlKey||modifiers.metaKey?[...new Set([...ids,...range])]:range;
  }else ids=[node.id];
 }else if(modifiers.ctrlKey||modifiers.metaKey){
  ids=ids.includes(node.id)?ids.filter(id=>id!==node.id):[...ids,node.id];
  selectionAnchorId=node.id;
 }else{
  ids=[node.id];selectionAnchorId=node.id;
 }
 window.AvicNiagara2Model.setNavigatorSelection(navigatorModel,ids);
 renderTree();
 if(Array.isArray(node.pathSegments))renderPathBar(node.pathSegments);
 else if(window.AvicNiagara2Model.pathKinds.includes(node.pathKind||node.type))
  renderPathBar([{kind:node.pathKind||node.type,label:node.label,ord:node.ord,id:node.id}]);
 else renderPathBar([]);
 setStatus(ids.length>1?ids.length+' items selected':node.label);
 log(ids.length>1?ids.length+' Navigator items selected':'Selected '+node.label);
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
 if(Number.isInteger(event.sessionGeneration)&&event.sessionGeneration!==navigatorModel.sessionGeneration)return false;
 switch(event.kind){
  case'added':model.addNavigatorNode(navigatorModel,event.parentId||null,event.node,event.index);break;
  case'removed':model.removeNavigatorNode(navigatorModel,event.nodeId);break;
  case'renamed':
  case'reordered':{
   const parent=event.parentId? navigatorModel.nodes[event.parentId]:null;
   if(!parent)break;
   document.dispatchEvent(new CustomEvent('avic:navigator-children-needed',{detail:{
    nodeId:parent.id,ord:parent.ord||null,reason:event.kind,sessionGeneration:navigatorModel.sessionGeneration
   }}));
   break;
  }
  case'replaced':model.replaceNavigatorNode(navigatorModel,event.nodeId,event.node);break;
  case'children-loaded':{
   const parent=model.markNavigatorChildrenLoaded(navigatorModel,event.nodeId,event.children);
   if(navigatorModel.expandedNodeIds.includes(parent.id))
    parent.childIds.forEach(id=>requestNavigatorChildren(navigatorModel.nodes[id]));
   break;
  }
  default:throw new TypeError('Unsupported normalized Navigator event: '+event.kind);
 }
 renderTree();
}
window.AvicWorkbenchPath=Object.freeze({
 set:renderPathBar,clear(){renderPathBar([])},get(){return activePath.map(segment=>({...segment}))},
 submitOrd:setPathFromOrd,edit:enterPathEdit,getRecentOrds(){return [...recentPathOrds]}
});
window.AvicWorkbenchConsole=Object.freeze({
 append:appendConsoleLine,clear(){ $('#console-output').replaceChildren(); },
 execute:submitConsoleCommand,getHistory(){return [...consoleHistory]},
 setConnected(connected){consoleCommand.disabled=!connected;consoleCommand.placeholder=connected?'Enter console command':'Console is not connected';},
 setBusy(value){consoleBusy=value===true;consoleCommand.disabled=consoleBusy;},
 focus(){if(!consoleCommand.disabled)consoleCommand.focus();}
});
function niagaraIconUrl(icon) {
 const value = String(icon || '').replaceAll('\\', '/');
 let relative;
 if (value.startsWith('module://icons/')) relative = value.slice(15);
 else if (value.startsWith('icons/')) relative = value.slice(6);
 else if (value.startsWith('x16/')) relative = value;
 else if (value.startsWith('module://')) relative = value.split('/').slice(-2).join('/');
 else relative = 'x16/' + value.replace(/^\/+/, '');
 return './assets/niagara/icons/' + relative.split('/').map(encodeURIComponent).join('/');
}
/* Context menus are provider-owned: BNavMenuAgent builds them per BObject/Subject.
   The browser accepts the normalized menu returned by the Station adapter only. */
let contextMenuElement=null;
function closeNavigatorContextMenu(){
 if(contextMenuElement){contextMenuElement.remove();contextMenuElement=null;}
}
function normalizeContextItems(items){
 const normalized=[];
 (items||[]).forEach(item=>{
  if(item===null||item?.separator===true){
   if(normalized.length&&normalized[normalized.length-1]!==null)normalized.push(null);
   return;
  }
  if(!item||typeof item.id!=='string'||typeof item.label!=='string')return;
  normalized.push({...item,children:Array.isArray(item.children)?normalizeContextItems(item.children):item.children});
 });
 if(normalized[normalized.length-1]===null)normalized.pop();
 return normalized;
}
function appendContextItems(host,items){
 if(!Array.isArray(items))throw new TypeError('Context menu items must be an array');
 items.forEach(item=>{
  if(item===null||item.separator===true){
   const separator=document.createElement('div');separator.className='niagara-context-separator';separator.setAttribute('role','separator');host.append(separator);return;
  }
  if(!item||typeof item.id!=='string'||typeof item.label!=='string')throw new TypeError('Context menu item requires provider id and label');
  const row=document.createElement('div');row.className='niagara-context-entry';
  const button=document.createElement('button');button.type='button';button.textContent=item.label;
  button.disabled=item.enabled===false;button.setAttribute('role','menuitem');button.dataset.command=item.id;
  if(typeof item.icon==='string'&&item.icon){
   const icon=document.createElement('img');icon.className='niagara-context-icon';
   icon.src=niagaraIconUrl(item.icon);
   icon.alt='';icon.onerror=()=>icon.remove();button.prepend(icon);
  }
  if(typeof item.shortcut==='string'&&item.shortcut){
   const shortcut=document.createElement('span');shortcut.className='niagara-context-shortcut';shortcut.textContent=item.shortcut;button.append(shortcut);
  }
  if(Array.isArray(item.children)){
   row.classList.add('has-submenu');button.classList.add('submenu-trigger');
   button.setAttribute('aria-haspopup','true');button.setAttribute('aria-expanded','false');
   const arrow=document.createElement('span');arrow.textContent='›';arrow.className='submenu-arrow';button.append(arrow);
   const child=document.createElement('div');child.className='niagara-context-submenu';child.setAttribute('role','menu');child.setAttribute('aria-label',item.label);
   button.addEventListener('click',event=>{
    event.preventDefault();event.stopPropagation();
    const opening=button.getAttribute('aria-expanded')!=='true';
    host.querySelectorAll(':scope > .niagara-context-entry.has-submenu > button[aria-expanded="true"]')
     .forEach(other=>{if(other!==button)other.setAttribute('aria-expanded','false')});
    button.setAttribute('aria-expanded',String(opening));
    if(opening)child.querySelector('button:not(:disabled)')?.focus();
   });
   button.addEventListener('mouseenter',()=>{
    host.querySelectorAll(':scope > .niagara-context-entry.has-submenu > button[aria-expanded="true"]')
     .forEach(other=>{if(other!==button)other.setAttribute('aria-expanded','false')});
    button.setAttribute('aria-expanded','true');
   });
   row.addEventListener('mouseleave',()=>button.setAttribute('aria-expanded','false'));
   appendContextItems(child,item.children);row.append(button,child);
  }else{
   button.addEventListener('click',()=>{
    document.dispatchEvent(new CustomEvent('avic:navigator-command',{detail:{
     commandId:item.id,nodeIds:[...navigatorModel.selectedNodeIds],
     targetNodeId:contextMenuElement?.dataset.targetNodeId||null
    }}));
    closeNavigatorContextMenu();
   });
   row.append(button);
  }
  host.append(row);
 });
}
function showNavigatorContextMenu(model,position){
 if(!model||!Array.isArray(model.items))throw new TypeError('Provider context menu requires an items array');
 closeNavigatorContextMenu();
 const menu=document.createElement('div');menu.className='niagara-context-menu';menu.setAttribute('role','menu');
 menu.dataset.targetNodeId=typeof model.targetNodeId==='string'?model.targetNodeId:'';
 appendContextItems(menu,normalizeContextItems(model.items));
 const selected=[...navigatorModel.selectedNodeIds];
 if(selected.length===1){
  const refreshItem=model.refreshItem&&typeof model.refreshItem==='object'?model.refreshItem:{};
  const previous=menu.lastElementChild;
  if(previous&&!previous.classList.contains('niagara-context-separator')){
   const separator=document.createElement('div');separator.className='niagara-context-separator';
   separator.setAttribute('role','separator');menu.append(separator);
  }
  const refresh=document.createElement('div');refresh.className='niagara-context-entry';
  const refreshButton=document.createElement('button');refreshButton.type='button';
  refreshButton.textContent=typeof refreshItem.label==='string'?refreshItem.label:'Refresh';
  refreshButton.disabled=refreshItem.enabled===false;
  refreshButton.setAttribute('role','menuitem');refreshButton.dataset.command='navigator.refresh-node';
  if(typeof refreshItem.icon==='string'&&refreshItem.icon){
   const icon=document.createElement('img');icon.className='niagara-context-icon';
   icon.src=niagaraIconUrl(refreshItem.icon);icon.alt='';icon.onerror=()=>icon.remove();
   refreshButton.prepend(icon);
  }
  if(typeof refreshItem.shortcut==='string'&&refreshItem.shortcut){
   const shortcut=document.createElement('span');shortcut.className='niagara-context-shortcut';
   shortcut.textContent=refreshItem.shortcut;refreshButton.append(shortcut);
  }
  refreshButton.addEventListener('click',()=>{
   window.AvicWorkbenchNavigator.refreshNode(selected[0]);
   closeNavigatorContextMenu();
  });
  refresh.append(refreshButton);menu.append(refresh);
 }
 $('#workbench').append(menu);
 const x=Number.isFinite(position?.x)?position.x:12,y=Number.isFinite(position?.y)?position.y:12;
 menu.style.left=Math.max(0,Math.min(x,innerWidth-menu.offsetWidth-8))+'px';
 menu.style.top=Math.max(0,Math.min(y,innerHeight-menu.offsetHeight-8))+'px';
 contextMenuElement=menu;
 menu.querySelector('.niagara-context-entry > button:not(:disabled)')?.focus();
 return true;
}
document.addEventListener('pointerdown',event=>{
 if(contextMenuElement&&!contextMenuElement.contains(event.target))closeNavigatorContextMenu();
});
document.addEventListener('keydown',event=>{
 if(!contextMenuElement)return;
 if(event.key==='Escape'){event.preventDefault();closeNavigatorContextMenu();return}
 const active=document.activeElement;
 if(!contextMenuElement.contains(active))return;
 const row=active.closest('.niagara-context-entry');
 const parentMenu=active.closest('[role="menu"]');
 const direct=[...parentMenu.querySelectorAll(':scope > .niagara-context-entry > button:not(:disabled)')];
 const index=direct.indexOf(active);
 if(event.key==='ArrowDown'||event.key==='ArrowUp'||event.key==='Home'||event.key==='End'){
  event.preventDefault();
  const next=event.key==='Home'?0:event.key==='End'?direct.length-1:
   (index+(event.key==='ArrowDown'?1:-1)+direct.length)%direct.length;
  direct[next]?.focus();return;
 }
 if(event.key==='ArrowRight'&&row?.classList.contains('has-submenu')){
  event.preventDefault();row.querySelector(':scope > button')?.setAttribute('aria-expanded','true');
  row.querySelector('.niagara-context-submenu button:not(:disabled)')?.focus();return;
 }
 if(event.key==='ArrowLeft'){
  const submenu=active.closest('.niagara-context-submenu');
  if(submenu){event.preventDefault();const owner=submenu.parentElement?.querySelector(':scope > button');owner?.setAttribute('aria-expanded','false');owner?.focus()}
 }
});
window.AvicWorkbenchViews=Object.freeze({
 open:openViewTab,close:closeViewTab,activate:activateTab,reorder:reorderViewTab,
 next:selectNextViewTab,previous:selectPreviousViewTab,
 back(){return moveTabHistory(-1)},forward(){return moveTabHistory(1)},
 recordOrd(ord){const tab=activeViewTabId?viewTabs.get(activeViewTabId):null;return appendTabHistory(tab,ord)},
 getHistory(id=activeViewTabId){const tab=id?viewTabs.get(id):null,history=historyForTab(tab);return history?{entries:[...history.entries],current:history.current,canBack:history.current>0,canForward:history.current<history.entries.length-1}:null},
 getRecentOrds(){return [...recentPathOrds]},
 setModified:setViewTabModified,
 setFault(id,fault){const tab=viewTabs.get(id);if(!tab)return false;tab.fault=fault==null?null:String(fault);if(id===activeViewTabId)activateTab(id);return true;},
 getTabs(){return [...viewTabs.values()].map(({id,title,ord,modified,fault})=>({id,title,ord,modified,fault}))},
 getActive(){return activeViewTabId?viewTabs.get(activeViewTabId)||null:null;}
});
window.AvicWorkbenchNavigator=Object.freeze({
 showContextMenu:showNavigatorContextMenu,closeContextMenu:closeNavigatorContextMenu,
 applySnapshot:applyNavigatorSnapshot,applyEvent:applyNavigatorEvent,
 refreshNode(nodeId){
  const node=navigatorModel.nodes[nodeId];if(!node)return false;
  document.dispatchEvent(new CustomEvent('avic:navigator-refresh',{detail:{nodeId:node.id,ord:node.ord||null,sessionGeneration:navigatorModel.sessionGeneration}}));
  return true;
 },
 getSessionGeneration(){return navigatorModel.sessionGeneration},
 reset(){window.AvicNiagara2Model.resetNavigatorSession(navigatorModel);selectionAnchorId=null;renderTree();},
 getSelectedObject(){
  if(navigatorModel.selectedNodeIds.length!==1)return null;
  return navigatorModel.nodes[navigatorModel.selectedNodeIds[0]]||null;
 },
 getSelectedObjects(){
  return navigatorModel.selectedNodeIds.map(id=>navigatorModel.nodes[id]).filter(Boolean);
 },
 expandToOrd(baseOrd,ord){
  if(typeof baseOrd!=='string'||!baseOrd||typeof ord!=='string'||!ord)
   throw new TypeError('expandToOrd requires base ORD and target ORD');
  document.dispatchEvent(new CustomEvent('avic:navigator-expand-to-ord',{detail:{
   baseOrd,ord,sessionGeneration:navigatorModel.sessionGeneration
  }}));
  return true;
 },
 focusNode(nodeId){
  const node=navigatorModel.nodes[nodeId];if(!node)return false;
  const row=$('#station-tree [role="treeitem"]').find(el=>el.dataset.id===nodeId);
  if(!row)return false;
  row.focus();notifyNavigatorSessionActivity(node,'set-focus',null);return true;
 },
 doSelectAction(nodeId){
  const node=nodeId?navigatorModel.nodes[nodeId]:navigatorModel.selectedNodeIds.length===1
   ?navigatorModel.nodes[navigatorModel.selectedNodeIds[0]]:null;
  return activateNavigatorNode(node,'do-select-action');
 },
 getSelection(){return navigatorModel.selectedNodeIds.map(id=>navigatorModel.nodes[id]).filter(Boolean);},
 getNodeByOrd(ord){return window.AvicNiagara2Model.lookupNavigatorOrd(navigatorModel,ord);},
 getPath(){return activePath.map(segment=>({...segment}));},
 getSelectionParent(){
  const selected=navigatorModel.selectedNodeIds.map(id=>navigatorModel.nodes[id]).filter(Boolean);
  if(!selected.length)return null;
  const parentId=selected[0].parentId;
  return selected.every(node=>node.parentId===parentId)&&parentId
   ?navigatorModel.nodes[parentId]||null:null;
 },
 setReadonly(value){navigatorModel.readOnly=value===true;return navigatorModel.readOnly},
 getReadonly(){return navigatorModel.readOnly}
});
/* BViewTabbedPane port: tabs retain source identity, ORD, modified state and view payload.
   Tabs are created only from a Station/view provider; no sample tab is fabricated. */
const viewTabs=new Map();let activeViewTabId=null;
let draggedViewTabId=null,lastViewTabSwapId=null,lastViewTabSwapAt=0;
function niagaraTabName(ord,navDisplayName){
 let name=typeof navDisplayName==='string'&&navDisplayName?navDisplayName:null;
 if(!name&&typeof ord==='string'&&ord){
  const queries=ord.split('|');let query=queries[queries.length-1]||'';
  if(query.startsWith('view:')&&queries.length>1){
   const viewId=query.slice(5),colon=viewId.indexOf(':');
   if(colon>0)name=viewId.slice(colon+1);
   query=queries[queries.length-2]||'';
  }
  if(!name){const slash=query.indexOf('/');name=slash>0?query.slice(slash+1):query;}
 }
 if(!name)name=typeof ord==='string'&&ord?ord:'null';
 return name.length>25?'...'+name.slice(-25):name;
}
function selectNextViewTab(){
 const ids=[...viewTabs.keys()];if(!ids.length)return false;
 const index=ids.indexOf(activeViewTabId);return activateTab(ids[(index+1+ids.length)%ids.length]);
}
function selectPreviousViewTab(){
 const ids=[...viewTabs.keys()];if(!ids.length)return false;
 const index=ids.indexOf(activeViewTabId);return activateTab(ids[(index-1+ids.length)%ids.length]);
}
function renderTabs(){
 const strip=$('#tab-strip');strip.replaceChildren();
 const left=document.createElement('button');left.type='button';left.className='tab-scroll tab-scroll-left';left.textContent='‹';left.title='Scroll tabs left';left.setAttribute('aria-label','Scroll tabs left');
 const list=document.createElement('div');list.className='tab-list';list.setAttribute('role','presentation');
 const right=document.createElement('button');right.type='button';right.className='tab-scroll tab-scroll-right';right.textContent='›';right.title='Scroll tabs right';right.setAttribute('aria-label','Scroll tabs right');
 const closeCurrent=document.createElement('button');closeCurrent.type='button';closeCurrent.className='tab-control-close';closeCurrent.textContent='×';closeCurrent.title='Close current tab';closeCurrent.setAttribute('aria-label','Close current tab');
 closeCurrent.disabled=!activeViewTabId||viewTabs.size<=1;closeCurrent.addEventListener('click',()=>{if(activeViewTabId)closeViewTab(activeViewTabId)});
 left.addEventListener('click',()=>list.scrollBy({left:-Math.max(120,list.clientWidth*.7),behavior:'smooth'}));
 right.addEventListener('click',()=>list.scrollBy({left:Math.max(120,list.clientWidth*.7),behavior:'smooth'}));
 for(const tab of viewTabs.values()){
  const button=document.createElement('button');button.type='button';button.className='work-tab'+(tab.id===activeViewTabId?' active':'');
  button.dataset.tab=tab.id;button.setAttribute('role','tab');button.setAttribute('aria-selected',String(tab.id===activeViewTabId));
  button.setAttribute('aria-label',(tab.modified?'Modified: ':'')+tab.title+', close button at end');button.tabIndex=tab.id===activeViewTabId?0:-1;button.draggable=true;
  const title=document.createElement('span');title.textContent=(tab.modified?'• ':'')+tab.title;
  button.append(title);
  button.addEventListener('click',()=>activateTab(tab.id));
  button.addEventListener('auxclick',event=>{if(event.button===1){event.preventDefault();closeViewTab(tab.id)}});
  button.addEventListener('keydown',event=>{
   const ids=[...viewTabs.keys()],index=ids.indexOf(tab.id);
   if(event.key==='ArrowRight'||event.key==='ArrowLeft'){
    event.preventDefault();const next=(index+(event.key==='ArrowRight'?1:-1)+ids.length)%ids.length;
    activateTab(ids[next]);list.querySelector('[data-tab="'+CSS.escape(ids[next])+'"]')?.focus();
   }
  });
  button.addEventListener('dragstart',event=>{
   draggedViewTabId=tab.id;lastViewTabSwapId=null;event.dataTransfer.setData('text/plain',tab.id);event.dataTransfer.effectAllowed='move';
  });
  button.addEventListener('dragover',event=>{
   event.preventDefault();event.dataTransfer.dropEffect='move';
   const source=draggedViewTabId||event.dataTransfer.getData('text/plain');
   if(!source||source===tab.id)return;
   const now=Date.now();
   if(lastViewTabSwapId===tab.id&&now-lastViewTabSwapAt<=1000)return;
   if(reorderViewTab(source,tab.id,'swap')){draggedViewTabId=tab.id;lastViewTabSwapId=tab.id;lastViewTabSwapAt=now;}
  });
  button.addEventListener('drop',event=>{event.preventDefault();draggedViewTabId=null;lastViewTabSwapId=null});
  button.addEventListener('dragend',()=>{draggedViewTabId=null;lastViewTabSwapId=null});
  list.append(button);
 }
 strip.append(left,list,right,closeCurrent);
 const updateOverflow=()=>{
  const overflow=list.scrollWidth>list.clientWidth+1;
  left.hidden=!overflow||list.scrollLeft<=1;right.hidden=!overflow||list.scrollLeft+list.clientWidth>=list.scrollWidth-1;
 };
 list.addEventListener('scroll',updateOverflow,{passive:true});
 requestAnimationFrame(updateOverflow);
 const active=list.querySelector('.work-tab.active');if(active)active.scrollIntoView({block:'nearest',inline:'nearest'});
}
function notifyViewLifecycle(tab,phase,reason){
 if(!tab)return;
 const hook=phase==='activated'?tab.onActivate:tab.onDeactivate;
 try{if(typeof hook==='function')hook({id:tab.id,ord:tab.ord,reason})}
 catch(error){document.dispatchEvent(new CustomEvent('avic:view-lifecycle-error',{detail:{id:tab.id,phase,message:String(error)}}))}
 document.dispatchEvent(new CustomEvent('avic:view-lifecycle',{detail:{id:tab.id,ord:tab.ord,phase,reason}}));
}
function activateTab(id){
 const tab=viewTabs.get(id);if(!tab)return false;
 const changed=activeViewTabId!==id;
 const previous=changed&&activeViewTabId?viewTabs.get(activeViewTabId):null;
 if(previous)notifyViewLifecycle(previous,'deactivated','tab-selection');
 activeViewTabId=id;
 renderTabs();$('#current-path').textContent=tab.pathLabel||tab.ord||tab.title;
 const host=$('#view-host');host.replaceChildren();
 if(tab.fault){
  const fault=document.createElement('div');fault.className='view-fault';
  const icon=document.createElement('span');icon.className='view-fault-icon';icon.textContent='⚠';
  const message=document.createElement('span');message.textContent=tab.fault;fault.append(icon,message);host.append(fault);
 }else{
  if(!tab.renderedNode&&typeof tab.render==='function'){
   const rendered=tab.render();if(rendered instanceof Node)tab.renderedNode=rendered;
  }
  const content=tab.renderedNode||tab.content;
  if(content instanceof Node)host.append(content);
 }
 setStatus(tab.title);
 if(changed)notifyViewLifecycle(tab,'activated','tab-selection');
 document.dispatchEvent(new CustomEvent('avic:view-tab-selected',{detail:{id:tab.id,ord:tab.ord,modified:tab.modified}}));
 return true;
}
function openViewTab(input){
 if(!input||typeof input.id!=='string'||!input.id||typeof input.title!=='string'||!input.title)throw new TypeError('View tab requires source id and title');
 const ord=typeof input.ord==='string'?input.ord:null;
 const existing=viewTabs.get(input.id);
 const tab=existing||{id:input.id,renderedNode:null};
 tab.title=niagaraTabName(ord,input.navDisplayName||input.title);tab.ord=ord;
 tab.pathLabel=typeof input.pathLabel==='string'?input.pathLabel:null;
 tab.modified=input.modified===true;tab.fault=typeof input.fault==='string'?input.fault:null;
 tab.render=typeof input.render==='function'?input.render:null;
 tab.content=input.content instanceof Node?input.content:null;
 tab.onActivate=typeof input.onActivate==='function'?input.onActivate:null;
 tab.onDeactivate=typeof input.onDeactivate==='function'?input.onDeactivate:null;
 tab.beforeClose=typeof input.beforeClose==='function'?input.beforeClose:null;
 viewTabs.set(tab.id,tab);if(!existing&&ord)appendTabHistory(tab,ord);activateTab(tab.id);return tab;
}
function closeViewTab(id){
 const tab=viewTabs.get(id);if(!tab)return false;
 if(typeof tab.beforeClose==='function'&&tab.beforeClose()===false)return false;
 const request=new CustomEvent('avic:view-tab-before-close',{cancelable:true,detail:{id,ord:tab.ord,modified:tab.modified}});
 if(!document.dispatchEvent(request))return false;
 const ids=[...viewTabs.keys()],wasActive=activeViewTabId===id;
 if(wasActive&&ids.length>1){
  const previous=ids[(ids.indexOf(id)-1+ids.length)%ids.length];
  activateTab(previous);
 }else if(wasActive)notifyViewLifecycle(tab,'deactivated','tab-close');
 viewTabs.delete(id);
 if(wasActive&&!viewTabs.size){
  activeViewTabId=null;$('#view-host').replaceChildren();$('#current-path').textContent='';renderTabs();
 }else if(!wasActive)renderTabs();
 document.dispatchEvent(new CustomEvent('avic:view-tab-stopped',{detail:{id,ord:tab.ord,reason:'tab-close'}}));
 document.dispatchEvent(new CustomEvent('avic:view-tab-closed',{detail:{id,remaining:[...viewTabs.keys()]}}));
 return true;
}
function reorderViewTab(id,targetId,mode='move'){
 const ids=[...viewTabs.keys()],from=ids.indexOf(id),to=ids.indexOf(targetId);if(from<0||to<0||from===to)return false;
 if(mode==='swap'){[ids[from],ids[to]]=[ids[to],ids[from]];}
 else ids.splice(to,0,ids.splice(from,1)[0]);
 const ordered=ids.map(key=>[key,viewTabs.get(key)]);
 viewTabs.clear();ordered.forEach(([key,value])=>viewTabs.set(key,value));renderTabs();
 document.dispatchEvent(new CustomEvent('avic:view-tabs-reordered',{detail:{ids:[...ids],mode}}));return true;
}
function setViewTabModified(id,modified){const tab=viewTabs.get(id);if(!tab)return false;tab.modified=modified===true;renderTabs();return true}
function showHome(){$('#view-host').replaceChildren();renderPathBar([]);$('#tab-strip').replaceChildren();setStatus('Not connected');}
renderTree();
showHome();

function expandAll(open){
 Object.values(navigatorModel.nodes).forEach(node=>{
  if(!node.hasChildren)return;
  window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,node.id,open);
  if(open)requestNavigatorChildren(node);
 });
 renderTree();
}
/* NavTreeController.mousePressed() calls NavTreeNode.resetSession().
   Niagara resetSession() marks Fox-session user activity; it does not clear or rebuild children.
   Forward that activity to the Station adapter without mutating the browser-side tree. */
function notifyNavigatorSessionActivity(node,source,event){
 if(!node)return false;
 document.dispatchEvent(new CustomEvent('avic:navigator-session-activity',{detail:{
  nodeId:node.id,ord:node.ord||null,sessionGeneration:navigatorModel.sessionGeneration,
  source,pointerType:event?.pointerType||null,button:Number.isInteger(event?.button)?event.button:null
 }}));
 return true;
}
let lastPulsedNodeId=null;
$('#station-tree').addEventListener('pointerdown',event=>{
 const row=event.target.closest('[role="treeitem"]');
 if(!row)return;
 notifyNavigatorSessionActivity(navigatorModel.nodes[row.dataset.id],'mouse-pressed',event);
},{capture:true});
$('#station-tree').addEventListener('pointermove',event=>{
 const row=event.target.closest('[role="treeitem"]');
 const node=row&&navigatorModel.nodes[row.dataset.id];
 if(!node||node.id===lastPulsedNodeId)return;
 lastPulsedNodeId=node.id;
 notifyNavigatorSessionActivity(node,'pulse-viewport',event);
},{capture:true});
$('#station-tree').addEventListener('pointerleave',()=>{lastPulsedNodeId=null;},{capture:true});
$('#station-tree').addEventListener('focusin',event=>{
 const row=event.target.closest('[role="treeitem"]');
 if(row)notifyNavigatorSessionActivity(navigatorModel.nodes[row.dataset.id],'set-focus',null);
});
$('#station-tree').addEventListener('keydown',event=>{
 const row=event.target.closest('[role="treeitem"]');if(!row)return;
 const node=navigatorModel.nodes[row.dataset.id];if(!node)return;
 const rows=visibleNavigatorRows(),index=rows.indexOf(row);
 let targetId=null,rerender=false;
 if(event.key==='ArrowDown')targetId=rows[Math.min(rows.length-1,index+1)]?.dataset.id||null;
 else if(event.key==='ArrowUp')targetId=rows[Math.max(0,index-1)]?.dataset.id||null;
 else if(event.key==='ArrowRight'){
  if(node.hasChildren&&!navigatorModel.expandedNodeIds.includes(node.id)){
   window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,node.id,true);
   requestNavigatorChildren(node);rerender=true;
  }else if(node.childIds.length)targetId=node.childIds[0];
 }else if(event.key==='ArrowLeft'){
  if(navigatorModel.expandedNodeIds.includes(node.id)){
   window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,node.id,false);rerender=true;
  }else if(node.parentId)targetId=node.parentId;
 }else if(event.key==='Enter'){activateNavigatorNode(node,'keyboard');event.preventDefault();return}
 else if(event.key===' '){selectNode(node,event);event.preventDefault();return}
 else return;
 event.preventDefault();
 if(targetId){
  const targetNode=navigatorModel.nodes[targetId];
  if(targetNode)selectNode(targetNode);
 }
 if(rerender)renderTree();
 const focusId=targetId||node.id;
 const focusRow=$$('#station-tree [role="treeitem"]').find(el=>el.dataset.id===focusId);
 if(focusRow)focusRow.focus();
});
function renderMenuEntries(items,host){
 (items||[]).forEach(item=>{
  if(!item){const divider=document.createElement('div');divider.className='menu-divider';divider.setAttribute('role','separator');host.append(divider);return}
  const entry=document.createElement('div');entry.className='menu-entry';
  const button=document.createElement('button');button.type='button';button.textContent=item.label;
  button.dataset.command=item.id;button.setAttribute('role','menuitem');
  button.disabled=item.enabled===false;
  if(item.shortcut){const shortcut=document.createElement('span');shortcut.className='menu-shortcut';shortcut.textContent=item.shortcut;button.append(shortcut)}
  if(item.icon){const icon=document.createElement('img');icon.className='menu-item-icon';icon.src=niagaraIconUrl(item.icon);icon.alt='';button.prepend(icon)}
  if(item.children){
   entry.classList.add('has-submenu');button.classList.add('submenu-trigger');
   const arrow=document.createElement('span');arrow.className='submenu-arrow';arrow.textContent='›';button.append(arrow);
   const child=document.createElement('div');child.className='menu-submenu';child.setAttribute('role','menu');
   renderMenuEntries(item.children,child);entry.append(button,child);
  }else{
   button.addEventListener('click',()=>{ $('#menu-popup').hidden=true; action(item.id); });
   entry.append(button);
  }
  host.append(entry);
 });
}
function showMenu(name,anchor){
 const popup=$('#menu-popup');
 if(!popup.hidden&&anchor.getAttribute('aria-expanded')==='true'){
  popup.hidden=true;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'));return;
 }
 popup.replaceChildren();popup.setAttribute('role','menu');renderMenuEntries(menuItems[name],popup);
 popup.style.left=anchor.offsetLeft+'px';popup.hidden=false;
 $('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded',String(b===anchor)));
}
function action(name){
 const requestStationCommand=command=>{
  document.dispatchEvent(new CustomEvent('avic:workbench-command',{detail:{command,source:'menu'}}));
  log('Command requires the Niagara Station command provider: '+command);
 };
 switch(name){
  case'edit-path':enterPathEdit();break;
  case'console':case'hideConsole':$('#console-pane').hidden=!$('#console-pane').hidden;$('#console-splitter').hidden=$('#console-pane').hidden;break;
  case'collapse all':case'collapse-tree':expandAll(false);break;
  case'expand all':case'expand-tree':expandAll(true);break;
  case'back':window.AvicWorkbenchViews.back();break;
  case'forward':window.AvicWorkbenchViews.forward();break;
  case'nextTab':case'next-tab':window.AvicWorkbenchViews.next();break;
  case'prevTab':case'previous-tab':window.AvicWorkbenchViews.previous();break;
  case'closeTab':case'close-tab':if(window.AvicWorkbenchViews.getTabs().length>1&&window.AvicWorkbenchViews.getActive())window.AvicWorkbenchViews.close(window.AvicWorkbenchViews.getActive().id);break;
  case'closeOtherTabs':case'close-other-tabs':{
   const active=window.AvicWorkbenchViews.getActive();
   if(active)window.AvicWorkbenchViews.getTabs().filter(tab=>tab.id!==active.id).forEach(tab=>window.AvicWorkbenchViews.close(tab.id));
   break;
  }
  case'refresh':case'refreshTabs':log('Refresh requested; no Station session is connected.');break;
  case'clear console':case'clear-console':window.AvicWorkbenchConsole.clear();break;
  case'consolePrev':if(consoleHistory.length){consoleHistoryIndex=Math.max(0,consoleHistoryIndex-1);consoleCommand.value=consoleHistory[consoleHistoryIndex]||'';}consoleCommand.focus();break;
  case'consoleNext':if(consoleHistoryIndex<consoleHistory.length)consoleHistoryIndex++;consoleCommand.value=consoleHistory[consoleHistoryIndex]||'';consoleCommand.focus();break;
  case'consoleKill':document.dispatchEvent(new CustomEvent('avic:console-kill'));break;
  case'open':case'sidebars':case'addBookmark':case'bookmarkAllTabs':case'manageBookmarks':case'nonFipsRestart':case'fipsRestart':requestStationCommand(name);break;
  default:requestStationCommand(name);
 }
 setStatus(name);
}
function normalizeMenuItem(item){
 if(item===null)return null;
 if(!item||typeof item!=='object')throw new TypeError('Menu item must be an object or separator');
 return {
  id:String(item.id),label:String(item.label),enabled:item.enabled!==false,
  icon:typeof item.icon==='string'?item.icon:null,
  shortcut:typeof item.shortcut==='string'?item.shortcut:null,
  capability:typeof item.capability==='string'?item.capability:null,
  children:Array.isArray(item.children)?item.children.map(normalizeMenuItem):null
 };
}
window.AvicWorkbenchMenus=Object.freeze({
 applyProfile(profile){
  if(!profile||typeof profile!=='object')throw new TypeError('Niagara menu profile must be an object');
  menuProfile.kiosk=profile.kiosk===true;
  menuProfile.isFips=profile.isFips===true;
  menuProfile.canHyperlinkFox=profile.canHyperlinkFox===true;
  menuProfile.hasSideBar=profile.hasSideBar===true;
  menuProfile.sidebars=Array.isArray(profile.sidebars)?profile.sidebars:[];
  menuProfile.tools=Array.isArray(profile.tools)?profile.tools:[];
  menuProfile.connectionCommands=Array.isArray(profile.connectionCommands)?profile.connectionCommands:[];
  menuProfile.bookmarkItems=Array.isArray(profile.bookmarkItems)?profile.bookmarkItems:[];
  menuProfile.bookmarkHasTarget=profile.bookmarkHasTarget===true;
  menuProfile.bookmarkTabCount=Number.isFinite(profile.bookmarkTabCount)?profile.bookmarkTabCount:0;
  rebuildSourceMenus();
  const active=$('.menu-trigger[aria-expanded="true"]')[0];
  if(active)showMenu(active.dataset.menu,active);
  return true;
 },
 update(name,items){
  if(!Object.prototype.hasOwnProperty.call(menuItems,name)||!Array.isArray(items))
   throw new TypeError('Menu update requires a known Niagara menu and an item array');
  menuItems[name]=items.map(normalizeMenuItem);
  const active=$('.menu-trigger[aria-expanded="true"]')[0];
  if(active&&active.dataset.menu===name){const popup=$('#menu-popup');popup.replaceChildren();renderMenuEntries(menuItems[name],popup);}
  return true;
 },
 setEnabled(commandId,enabled){
  const walk=items=>(items||[]).forEach(item=>{if(item){if(item.id===commandId)item.enabled=enabled===true;if(item.children)walk(item.children)}});
  Object.values(menuItems).forEach(walk);
  const active=$('.menu-trigger[aria-expanded="true"]')[0];
  if(active)showMenu(active.dataset.menu,active);
 }
});
$('.menu-trigger').forEach(b=>b.addEventListener('click',()=>showMenu(b.dataset.menu,b)));
document.addEventListener('click',e=>{if(!e.target.closest('.menu-bar')){$('#menu-popup').hidden=true;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'))}});
document.addEventListener('keydown',e=>{if(e.key==='Escape'){$('#menu-popup').hidden=true;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'))}});
document.addEventListener('click',e=>{const b=e.target.closest('[data-action]');if(b)action(b.dataset.action)});
function applyNavigatorQuickSearch(query){
 const host=$('#station-tree'),q=query.trim().toLocaleLowerCase();
 if(!q){renderTree();return}
 function visit(container){
  let any=false;
  [...container.children].forEach(row=>{
   if(!row.classList.contains('tree-row'))return;
   const childBox=row.nextElementSibling?.classList.contains('tree-children')?row.nextElementSibling:null;
   const descendants=childBox?visit(childBox):false;
   const own=row.querySelector('.tree-label')?.textContent.toLocaleLowerCase().includes(q)??false;
   row.hidden=!(own||descendants);
   if(childBox){childBox.hidden=!(own||descendants);if(own||descendants)childBox.querySelectorAll('.tree-children').forEach(box=>{if(box.parentElement.querySelector('.tree-row')?.hidden===false)box.hidden=false})}
   any=any||own||descendants;
  });
  return any;
 }
 visit(host);
}
$('#menu-bar-profile-quick-search').addEventListener('input',e=>applyNavigatorQuickSearch(e.target.value));
$('#station-tree').addEventListener('keydown',event=>{
 const rows=visibleNavigatorRows(),current=event.target.closest('.tree-row');
 if(!current)return;
 const index=rows.indexOf(current),id=current.dataset.id,node=navigatorModel.nodes[id];
 let target=null;
 if(event.key==='ArrowDown')target=rows[index+1]||null;
 else if(event.key==='ArrowUp')target=rows[index-1]||null;
 else if(event.key==='Home')target=rows[0]||null;
 else if(event.key==='End')target=rows[rows.length-1]||null;
 else if(event.key==='ArrowLeft'){
  if(node?.hasChildren&&navigatorModel.expandedNodeIds.includes(id)){
   window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,id,false);renderTree();target=$('[data-id="'+CSS.escape(id)+'"]');
  }else{
   const group=current.parentElement.closest('.tree-children');
   target=group?.previousElementSibling?.classList.contains('tree-row')?group.previousElementSibling:null;
  }
 }else if(event.key==='ArrowRight'){
  if(node?.hasChildren&&!navigatorModel.expandedNodeIds.includes(id)){
   window.AvicNiagara2Model.setNavigatorExpanded(navigatorModel,id,true);requestNavigatorChildren(node);renderTree();target=$('[data-id="'+CSS.escape(id)+'"]');
  }else{
   const group=current.nextElementSibling;
   target=group?.classList.contains('tree-children')?group.querySelector('.tree-row'):null;
  }
 }else if(event.key==='Enter'||event.key===' '){
  event.preventDefault();if(node)selectNode(node,{});return;
 }else return;
 event.preventDefault();
 if(target){target.focus();const targetNode=navigatorModel.nodes[target.dataset.id];if(targetNode)selectNode(targetNode,{});}
});
$('.nav-tab').forEach(b=>b.addEventListener('click',()=>{
 $('.nav-tab').forEach(x=>{const active=x===b;x.classList.toggle('active',active);x.setAttribute('aria-selected',String(active))});
 const tree=$('.tree-scroll'),toolbar=$('.tree-toolbar');
 if(b.dataset.nav==='tree'){tree.hidden=false;toolbar.hidden=false;$('.navigator-status').textContent='Station navigation tree';}
 else if(b.dataset.nav==='search'){tree.hidden=true;toolbar.hidden=true;$('.navigator-status').textContent='Search view is not yet ported from the Niagara source.';}
 else{tree.hidden=true;toolbar.hidden=true;$('.navigator-status').textContent='Navigation history view is not yet ported from the Niagara source.';}
}));
$('[data-action="edit-path"]').forEach(b=>b.addEventListener('dblclick',enterPathEdit));
function resize(splitter,orientation,apply){let start=0,base=0;splitter.addEventListener('pointerdown',e=>{start=orientation==='x'?e.clientX:e.clientY;base=orientation==='x'?$('#navigator').getBoundingClientRect().width:$('#console-pane').getBoundingClientRect().height;splitter.setPointerCapture(e.pointerId)});splitter.addEventListener('pointermove',e=>{if(!splitter.hasPointerCapture(e.pointerId))return;apply(base+(orientation==='x'?e.clientX-start:start-e.clientY))});splitter.addEventListener('pointerup',e=>{if(splitter.hasPointerCapture(e.pointerId))splitter.releasePointerCapture(e.pointerId)})}
resize($('#nav-splitter'),'x',v=>$('#navigator').style.width=Math.max(170,Math.min(innerWidth*.48,v))+'px');resize($('#console-splitter'),'y',v=>$('#console-pane').style.height=Math.max(65,Math.min(innerHeight*.55,v))+'px');
setStatus('Not connected');
})();