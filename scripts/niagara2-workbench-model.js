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
  return Object.freeze({kind:segment.kind,label:segment.label,ord:typeof segment.ord==='string'?segment.ord:null,id:segment.id??null});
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
  parentId:typeof node.parentId==='string'?node.parentId:null,
  childIds:Object.freeze([...(node.childIds||[])]),
  childrenLoaded:node.childrenLoaded===true,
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
 if(node.ord)delete state.ordIndex[node.ord];
 delete state.nodes[nodeId];
 state.expandedNodeIds=state.expandedNodeIds.filter(id=>id!==nodeId);
 state.selectedNodeIds=state.selectedNodeIds.filter(id=>id!==nodeId);
 if(state.rootNodeId===nodeId){state.rootNodeId=null;state.rootOrd=null;}
 for(const [id,parent] of Object.entries(state.nodes)){
  if(parent.childIds.includes(nodeId)){
   const childIds=parent.childIds.filter(id=>id!==nodeId);
   state.nodes[id]=Object.freeze({...parent,childIds,hasChildren:childIds.length>0||!parent.childrenLoaded});
  }
 }
 return true;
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
 createNavigatorState,setNavigatorRoot,upsertNavigatorNode,removeNavigatorNode,
 setNavigatorSelection,setNavigatorExpanded,lookupNavigatorOrd,resetNavigatorSession
});
})();