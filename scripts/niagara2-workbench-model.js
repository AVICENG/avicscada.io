(()=>{'use strict';
/*
 * Niagara 2 Workbench contract model.
 * Source evidence: niagara2.zip / workbench-wb.jar:
 * BNavTree, NavTreeModel, DefaultNavTreeModel, NavTreeNode,
 * NavTreeNodeRenderer, NavTreeController, BPathBar, BViewTabbedPane,
 * BConsolePane. Java is reference material only; AVIC executes no JVM.
 */
const regions=Object.freeze([
 {id:'application-profile',source:'BWbShell / BNiagaraWbShell',placement:'window'},
 {id:'menu-bar',source:'BMenuBar / BFxMenuBar',placement:'top'},
 {id:'toolbar',source:'BToolBar / BFxToolBar',placement:'top'},
 {id:'navigator',source:'BNavTree / BNavSideBar',placement:'left',resizable:true},
 {id:'path-bar',source:'BPathBar / BHxPathBar',placement:'center-top'},
 {id:'view-tabs',source:'BViewTabbedPane / BHxPxTabbedPane',placement:'center-top'},
 {id:'view-host',source:'BWbPane / BHxView',placement:'center'},
 {id:'sidebars',source:'BWbSideBarManager / BPaletteSideBar / BBookmarkSideBar / BJobSideBar',placement:'dockable'},
 {id:'console',source:'BConsole / BConsolePane',placement:'bottom',resizable:true},
 {id:'status',source:'BWbStatusBar / BJobStatusBar',placement:'bottom'}
]);
const pathKinds=Object.freeze(['host','station','file','module','slot','tag','spy','resolve','virtual','nav-file','zip','http','empty']);
const navigatorModes=Object.freeze(['tree','search','history']);
const sidebarKinds=Object.freeze(['navigator','palette','bookmarks','jobs']);
const commands=Object.freeze({
 shell:['open-ord','open-file','open-directory','open-query','find-stations','new-window','new-tab','close-tab','close-other-tabs','next-tab','previous-tab','save','save-all','export','back','forward','up-level','recent-ords','home','refresh','refresh-tabs','session-info','logoff','exit'],
 navigator:['refresh-tree','new-tree','sync-tree','go-into','show-details'],
 session:['connect','disconnect','close-session'],
 component:['find','new-component','edit-tags','export'],
 file:['new-file','new-directory','find-files'],
 console:['toggle','clear','previous-entry','next-entry','kill'],
 sidebar:['show','hide','select-mode']
});
function createState(){
 return {session:{kind:'disconnected',stationId:null,permissions:[]},selection:null,
  navigator:{mode:'tree',treeId:null,expanded:[],selectedNodeId:null},
  path:[],tabs:[],activeTabId:null,
  sidebars:{navigator:true,palette:false,bookmarks:false,jobs:false},
  console:{visible:true,lines:[],history:[],historyIndex:-1},
  jobs:[],status:{message:'Ready',severity:'info'}};
}
function validatePath(path){
 if(!Array.isArray(path))throw new TypeError('Path must be an array');
 return path.map((segment,index)=>{
  if(!segment||!pathKinds.includes(segment.kind)||typeof segment.label!=='string')
   throw new TypeError('Invalid Niagara path segment at index '+index);
  const items=Array.isArray(segment.menuItems)?segment.menuItems.map((item,itemIndex)=>{
   if(!item||typeof item.label!=='string')throw new TypeError('Invalid path menu item at '+index+':'+itemIndex);
   return Object.freeze({id:typeof item.id==='string'?item.id:null,label:item.label,
    ord:typeof item.ord==='string'?item.ord:null,icon:typeof item.icon==='string'?item.icon:null,
    enabled:item.enabled!==false,kind:typeof item.kind==='string'?item.kind:'hyperlink'});
  }):[];
  const groups=Array.isArray(segment.menuGroups)?segment.menuGroups.map((group,groupIndex)=>{
   if(!group||typeof group.label!=='string'||!Array.isArray(group.items))throw new TypeError('Invalid path menu group at '+index+':'+groupIndex);
   return Object.freeze({id:typeof group.id==='string'?group.id:null,label:group.label,
    icon:typeof group.icon==='string'?group.icon:null,
    items:Object.freeze(group.items.map((item,itemIndex)=>{
     if(!item||typeof item.label!=='string')throw new TypeError('Invalid path menu group item at '+index+':'+groupIndex+':'+itemIndex);
     return Object.freeze({id:typeof item.id==='string'?item.id:null,label:item.label,
      ord:typeof item.ord==='string'?item.ord:null,icon:typeof item.icon==='string'?item.icon:null,
      enabled:item.enabled!==false,kind:typeof item.kind==='string'?item.kind:'hyperlink'});
    }))});
  }):[];
  return Object.freeze({kind:segment.kind,label:segment.label,
   ord:typeof segment.ord==='string'?segment.ord:null,id:segment.id??null,
   agentId:typeof segment.agentId==='string'?segment.agentId:null,
   baseOrd:typeof segment.baseOrd==='string'?segment.baseOrd:null,
   query:typeof segment.query==='string'?segment.query:null,
   resolvedType:typeof segment.resolvedType==='string'?segment.resolvedType:null,
   icon:typeof segment.icon==='string'?segment.icon:null,
   enabled:segment.enabled!==false,pinArrow:segment.pinArrow===true,
   menuKind:['host','view','agent'].includes(segment.menuKind)?segment.menuKind:null,
   menuItems:Object.freeze(items),menuGroups:Object.freeze(groups),
   navId:typeof segment.navId==='string'?segment.navId:null,
   navParentIds:Object.freeze(Array.isArray(segment.navParentIds)?segment.navParentIds.filter(x=>typeof x==='string'):[]),
   isRoot:segment.isRoot===true,isSession:segment.isSession===true,
   withinRoot:segment.withinRoot!==false,hasCommand:segment.hasCommand===true,
   commandMode:segment.commandMode==='newTab'?'newTab':'replace',
   error:typeof segment.error==='string'?segment.error:null
  });
 });
}
/*
 * Navigator state mirrors the source separation:
 * DefaultNavTreeModel supplies a real BINavNode root;
 * NavTreeNode retains source identity/ORD/icon and lazily builds children;
 * NavTreeController owns selection and focus; BNavTree subscribes to NavEvent.
 * No root or child is fabricated when no Station navigation session exists.
 */
function createNavigatorState(){
 return {rootNodeId:null,rootOrd:null,nodes:Object.create(null),ordIndex:Object.create(null),
  expandedNodeIds:[],selectedNodeIds:[],readOnly:false,sessionGeneration:0};
}
function validateNode(node){
 if(!node||typeof node.id!=='string'||!node.id||typeof node.label!=='string'||typeof node.type!=='string')
  throw new TypeError('Navigator node requires source id, label and type');
 if(node.childIds!==undefined&&(!Array.isArray(node.childIds)||node.childIds.some(id=>typeof id!=='string')))
  throw new TypeError('Navigator childIds must be an array of source node ids');
 return Object.freeze({
  id:node.id,label:node.label,type:node.type,
  ord:typeof node.ord==='string'?node.ord:null,
  icon:typeof node.icon==='string'?node.icon:null,
  pathKind:typeof node.pathKind==='string'&&pathKinds.includes(node.pathKind)?node.pathKind:null,
  pathSegments:node.pathSegments===undefined?null:Object.freeze(validatePath(node.pathSegments)),
  parentId:typeof node.parentId==='string'?node.parentId:null,
  childIds:Object.freeze([...(node.childIds||[])]),
  childrenLoaded:node.childrenLoaded===true,
  pendingMove:node.pendingMove===true,
  dragOver:node.dragOver===true,
  isLocalHost:node.isLocalHost===true,
  kioskAccessible:node.kioskAccessible!==false,
  hiddenSlot:node.hiddenSlot===true,
  hasChildren:node.hasChildren===true||((node.childIds||[]).length>0)
 });
}
function setNavigatorRoot(state,root){
 if(!root||typeof root.id!=='string')throw new TypeError('A real navigation root is required');
 const node=validateNode(root);
 state.nodes[node.id]=node;state.rootNodeId=node.id;state.rootOrd=node.ord;
 if(node.ord)state.ordIndex[node.ord]=node.id;
 return state;
}
function upsertNavigatorNode(state,input){
 const node=validateNode(input);
 const previous=state.nodes[node.id];
 if(previous&&previous.ord&&previous.ord!==node.ord)delete state.ordIndex[previous.ord];
 state.nodes[node.id]=node;
 if(node.ord)state.ordIndex[node.ord]=node.id;
 return node;
}
function removeNavigatorNode(state,nodeId){
 const node=state.nodes[nodeId];if(!node)return false;
 const descendants=[...node.childIds];
 descendants.forEach(id=>removeNavigatorNode(state,id));
 if(node.ord)delete state.ordIndex[node.ord];
 delete state.nodes[nodeId];
 state.expandedNodeIds=state.expandedNodeIds.filter(id=>id!==nodeId);
 state.selectedNodeIds=state.selectedNodeIds.filter(id=>id!==nodeId);
 if(state.rootNodeId===nodeId){state.rootNodeId=null;state.rootOrd=null;}
 if(node.parentId&&state.nodes[node.parentId]){
  const parent=state.nodes[node.parentId],childIds=parent.childIds.filter(id=>id!==nodeId);
  state.nodes[node.parentId]=Object.freeze({...parent,childIds:Object.freeze(childIds),hasChildren:childIds.length>0||!parent.childrenLoaded});
 }
 return true;
}
function attachChild(state,parentId,childId,index){
 const parent=state.nodes[parentId],child=state.nodes[childId];
 if(!parent||!child)throw new TypeError('Parent and child must exist in the Navigator model');
 /* NavTreeModel.makeNavTreeNode(): hidden component slots are omitted;
    kiosk accessibility is checked only beneath the local-host root. */
 if(child.hiddenSlot||(parent.isLocalHost&&child.kioskAccessible===false)){
  if(child.ord)delete state.ordIndex[child.ord];
  delete state.nodes[childId];
  return null;
 }
 if(childId===parentId)throw new TypeError('A Navigator node cannot be its own parent');
 let cursor=parent;
 while(cursor&&cursor.parentId){if(cursor.parentId===childId)throw new TypeError('Navigator hierarchy cannot contain cycles');cursor=state.nodes[cursor.parentId];}
 if(child.parentId&&child.parentId!==parentId&&state.nodes[child.parentId]){
  const oldParent=state.nodes[child.parentId];
  state.nodes[child.parentId]=Object.freeze({...oldParent,childIds:Object.freeze(oldParent.childIds.filter(id=>id!==childId))});
 }
 const ids=parent.childIds.filter(id=>id!==childId);
 const at=Number.isInteger(index)?Math.max(0,Math.min(index,ids.length)):ids.length;
 ids.splice(at,0,childId);
 state.nodes[parentId]=Object.freeze({...parent,childIds:Object.freeze(ids),hasChildren:true});
 state.nodes[childId]=Object.freeze({...child,parentId});
 return state.nodes[childId];
}
function addNavigatorNode(state,parentId,input,index){
 const node=upsertNavigatorNode(state,input);
 if(!parentId){if(state.rootNodeId)throw new TypeError('Navigator root already exists');state.rootNodeId=node.id;state.rootOrd=node.ord;return node;}
 return attachChild(state,parentId,node.id,index);
}
function renameNavigatorNode(state,nodeId,label){
 const node=state.nodes[nodeId];if(!node)throw new TypeError('Unknown Navigator node');
 if(typeof label!=='string'||!label)throw new TypeError('Navigator label must be non-empty');
 state.nodes[nodeId]=Object.freeze({...node,label});return state.nodes[nodeId];
}
function reorderNavigatorNode(state,nodeId,parentId,index){
 const node=state.nodes[nodeId];if(!node)throw new TypeError('Unknown Navigator node');
 const oldParent=node.parentId&&state.nodes[node.parentId];
 if(oldParent)state.nodes[oldParent.id]=Object.freeze({...oldParent,childIds:Object.freeze(oldParent.childIds.filter(id=>id!==nodeId)),hasChildren:oldParent.childIds.length>1||!oldParent.childrenLoaded});
 if(parentId)return attachChild(state,parentId,nodeId,index);
 state.nodes[nodeId]=Object.freeze({...node,parentId:null});
 return state.nodes[nodeId];
}
function replaceNavigatorNode(state,nodeId,input){
 const previous=state.nodes[nodeId];if(!previous)throw new TypeError('Unknown Navigator node');
 if(!input||typeof input.id!=='string'||!input.id)throw new TypeError('Replacement node requires an id');
 const replacement=validateNode({...input,parentId:previous.parentId,childIds:input.childIds??previous.childIds});
 const parentForAdmission=previous.parentId&&state.nodes[previous.parentId];
 if(replacement.hiddenSlot||(parentForAdmission?.isLocalHost&&replacement.kioskAccessible===false)){
  removeNavigatorNode(state,nodeId);return null;
 }
 if(replacement.id!==nodeId&&state.nodes[replacement.id])throw new TypeError('Replacement node id already exists');
 const parent=previous.parentId&&state.nodes[previous.parentId];
 if(parent){
  const ids=parent.childIds.map(id=>id===nodeId?replacement.id:id);
  state.nodes[parent.id]=Object.freeze({...parent,childIds:Object.freeze(ids)});
 }
 const children=[...previous.childIds];
 if(previous.ord)delete state.ordIndex[previous.ord];
 delete state.nodes[nodeId];
 state.nodes[replacement.id]=replacement;
 if(replacement.ord)state.ordIndex[replacement.ord]=replacement.id;
 children.forEach(childId=>{const child=state.nodes[childId];if(child)state.nodes[childId]=Object.freeze({...child,parentId:replacement.id});});
 if(state.rootNodeId===nodeId){state.rootNodeId=replacement.id;state.rootOrd=replacement.ord;}
 state.selectedNodeIds=state.selectedNodeIds.map(id=>id===nodeId?replacement.id:id);
 state.expandedNodeIds=state.expandedNodeIds.map(id=>id===nodeId?replacement.id:id);
 return replacement;
}
function markNavigatorChildrenLoaded(state,nodeId,children){
 const parent=state.nodes[nodeId];if(!parent)throw new TypeError('Unknown Navigator node');
 if(!Array.isArray(children))throw new TypeError('Loaded children must be an array');
 const incoming=children.map(validateNode).filter(node=>!node.hiddenSlot&&!(parent.isLocalHost&&node.kioskAccessible===false)),ids=incoming.map(node=>node.id);
 if(new Set(ids).size!==ids.length)throw new TypeError('Duplicate child node id');
 incoming.forEach((node,index)=>{
  const raw=children[index],previous=state.nodes[node.id];
  const merged=previous?{
   ...node,parentId:nodeId,
   childIds:raw.childIds===undefined?previous.childIds:node.childIds,
   childrenLoaded:raw.childrenLoaded===undefined?previous.childrenLoaded:node.childrenLoaded,
   hasChildren:raw.hasChildren===undefined?(previous.hasChildren||node.childIds.length>0):(node.hasChildren||node.childIds.length>0)
  }:{...node,parentId:nodeId};
  upsertNavigatorNode(state,merged);
  attachChild(state,nodeId,node.id,index);
 });
 parent.childIds.filter(id=>!ids.includes(id)).forEach(id=>removeNavigatorNode(state,id));
 const current=state.nodes[nodeId];
 state.nodes[nodeId]=Object.freeze({...current,childIds:Object.freeze(ids),childrenLoaded:true,hasChildren:ids.length>0});
 return state.nodes[nodeId];
}
function setNavigatorSelection(state,nodeIds){
 if(!Array.isArray(nodeIds)||nodeIds.some(id=>!state.nodes[id]))throw new TypeError('Selection must reference existing Navigator nodes');
 state.selectedNodeIds=[...new Set(nodeIds)];
 return state.selectedNodeIds.map(id=>state.nodes[id]);
}
function setNavigatorExpanded(state,nodeId,expanded){
 const node=state.nodes[nodeId];if(!node)throw new TypeError('Unknown Navigator node');
 state.expandedNodeIds=expanded
  ?[...new Set([...state.expandedNodeIds,nodeId])]
  :state.expandedNodeIds.filter(id=>id!==nodeId);
 return node;
}
function lookupNavigatorOrd(state,ord){
 const id=state.ordIndex[ord];return id?state.nodes[id]||null:null;
}
function resetNavigatorSession(state){
 state.rootNodeId=null;state.rootOrd=null;state.nodes=Object.create(null);state.ordIndex=Object.create(null);
 state.expandedNodeIds=[];state.selectedNodeIds=[];state.sessionGeneration++;
 return state;
}
window.AvicNiagara2Model=Object.freeze({
 regions,pathKinds,navigatorModes,sidebarKinds,commands,createState,validatePath,validateNode,
 createNavigatorState,setNavigatorRoot,upsertNavigatorNode,attachChild,addNavigatorNode,removeNavigatorNode,
 renameNavigatorNode,reorderNavigatorNode,replaceNavigatorNode,markNavigatorChildrenLoaded,setNavigatorSelection,setNavigatorExpanded,lookupNavigatorOrd,resetNavigatorSession
});
})();