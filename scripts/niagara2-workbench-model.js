(()=>{'use strict';
/*
 * Niagara 2 Workbench contract model.
 * Source evidence: workbench-wb.jar, bajaui-wb.jar and hx-wb.jar in niagara2.zip.
 * This is an AVIC-native model; it does not load or execute Niagara Java classes.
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
function validateNode(node){
 if(!node||typeof node.id!=='string'||typeof node.label!=='string'||typeof node.type!=='string')
  throw new TypeError('Navigator node requires id, label and type');
 if(node.children!==undefined&&!Array.isArray(node.children))throw new TypeError('Navigator children must be an array');
 return Object.freeze({id:node.id,label:node.label,type:node.type,icon:node.icon??null,ord:node.ord??null,children:Object.freeze((node.children||[]).map(validateNode))});
}
window.AvicNiagara2Model=Object.freeze({regions,pathKinds,navigatorModes,sidebarKinds,commands,createState,validatePath,validateNode});
})();