(()=>{'use strict';
const $=s=>document.querySelector(s), $$=s=>[...document.querySelectorAll(s)];
const treeData=[
{id:'platform',label:'Platform',type:'platform',icon:'platform',children:[
{id:'platform-services',label:'Services',type:'folder',icon:'folder'},
{id:'platform-files',label:'Files',type:'folder',icon:'folder'},
{id:'platform-software',label:'Software Manager',type:'folder',icon:'folder'}
]},
{id:'station',label:'Station',type:'host',icon:'host',children:[
{id:'config',label:'Config',type:'folder',icon:'folder',children:[
{id:'drivers',label:'Drivers',type:'folder',icon:'folder',children:[
{id:'bacnet-network',label:'BACnetNetwork',type:'deviceNetwork',icon:'deviceNetwork',children:[
{id:'bacnet-devices',label:'Devices',type:'folder',icon:'folder',children:[
{id:'controller-1',label:'Controller 1',type:'device',icon:'device',children:[
{id:'points',label:'Points',type:'pointFolder',icon:'pointFolder',children:[
{id:'ai-1',label:'AI-1',type:'pointFolder',icon:'pointFolder'},
{id:'ao-1',label:'AO-1',type:'pointFolder',icon:'pointFolder'}
]}
]}
]}
]}
]}
]},
{id:'services',label:'Services',type:'folder',icon:'folder',children:[
{id:'alarm-service',label:'AlarmService',type:'alarm',icon:'alarm'},
{id:'history-service',label:'HistoryService',type:'history',icon:'history'}
]}
]}
]};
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
function renderTree(items,parent,depth=0){items.forEach(item=>{const row=document.createElement('div');row.className='tree-row';row.dataset.id=item.id;row.style.paddingLeft=(8+depth*16)+'px';row.setAttribute('role','treeitem');row.setAttribute('aria-expanded',item.children?'false':'');const toggle=document.createElement('button');toggle.className='tree-toggle';toggle.textContent=item.children?'▸':'';toggle.setAttribute('aria-label',item.children?'Expand '+item.label:'');if(item.children)toggle.setAttribute('aria-expanded','false');const icon=document.createElement('span');icon.className='tree-icon';const iconName=iconFiles[item.icon]||iconFiles[item.type]||null;if(iconName){const image=document.createElement('img');image.src='./assets/niagara/icons/x16/'+iconName+'.png';image.alt='';icon.append(image)}else{icon.textContent=item.icon||'';}const label=document.createElement('span');label.className='tree-label';label.textContent=item.label;row.append(toggle,icon,label);parent.append(row);let childBox=null;if(item.children){childBox=document.createElement('div');childBox.className='tree-children';childBox.hidden=true;parent.append(childBox);renderTree(item.children,childBox,depth+1);toggle.addEventListener('click',e=>{e.stopPropagation();childBox.hidden=!childBox.hidden;toggle.textContent='';toggle.setAttribute('aria-expanded',String(!childBox.hidden));row.setAttribute('aria-expanded',String(!childBox.hidden))})}row.addEventListener('click',()=>selectNode(item,row));});}
function selectNode(item,row){$$('.tree-row.selected').forEach(n=>n.classList.remove('selected'));row.classList.add('selected');$('#current-path').textContent=item.label;setStatus(item.label);log('Selected '+item.label);openObjectView(item)}
function openObjectView(item){const id='tab-'+item.id;let tab=$('[data-tab="'+item.id+'"]');if(!tab){tab=document.createElement('button');tab.className='work-tab';tab.dataset.tab=item.id;tab.textContent=item.label;$('#tab-strip').append(tab);tab.addEventListener('click',()=>activateTab(item.id))}activateTab(item.id);$('#view-host').innerHTML='<section class="welcome-view"><div class="view-title"><div><div class="eyebrow">STATION OBJECT</div><h1>'+escapeHtml(item.label)+'</h1><p>'+escapeHtml(item.id)+' · Niagara-style object view</p></div></div><div class="overview-grid"><article class="overview-panel"><h2>Properties</h2><div class="empty-state">Object properties will be populated from the Station model.</div></article><article class="overview-panel"><h2>Actions</h2><div class="empty-state">Commands and views are being mapped from the Niagara module classes.</div></article></div></section>';log('Opened view: '+item.label)}
function activateTab(id){$$('.work-tab').forEach(t=>t.classList.toggle('active',t.dataset.tab===id));const row=$('.tree-row[data-id="'+id+'"]');if(row)$('#current-path').textContent=row.querySelector('.tree-label').textContent}
function escapeHtml(s){return String(s).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]))}
function showHome(){const host=$('#view-host');host.innerHTML='<section class="welcome-view"><div class="view-title"><div><div class="eyebrow">NIAGARA WORKBENCH</div><h1>Station</h1><p>Navigation and engineering workspace</p></div><div class="status-pill"><i></i> Local preview</div></div><div class="overview-grid"><article class="overview-panel"><h2>Navigator</h2><p>Select an object in the tree to open its view. Expand Platform or Station to browse the navigation hierarchy.</p></article><article class="overview-panel"><h2>Station session</h2><dl><div><dt>Connection</dt><dd>Not connected</dd></div><div><dt>Runtime</dt><dd>Waiting for Station</dd></div><div><dt>Mode</dt><dd>Interface preview</dd></div></dl></article><article class="overview-panel wide"><h2>Workbench</h2><p>This is the visible HTML Workbench shell. Station data, live point values and commands will appear after the Rust Station connection is implemented.</p></article></div></section>';$('#current-path').textContent='Station';$('#tab-strip').innerHTML='<button class="work-tab active" data-tab="home">Station</button>';}\nrenderTree(treeData,$('#station-tree'));\nshowHome();
if(treeData.length===0){const empty=document.createElement('div');empty.className='tree-empty';empty.textContent='Connect to a Station to load its navigation tree.';$('#station-tree').append(empty);}
function expandAll(open){$$('.tree-children').forEach(c=>c.hidden=!open);$$('.tree-toggle').forEach(t=>{if(t.parentElement.getAttribute('aria-expanded')!=='')t.textContent=open?'▾':'▸'});$$('.tree-row[aria-expanded]').forEach(r=>{if(r.getAttribute('aria-expanded')!=='')r.setAttribute('aria-expanded',String(open))})}
function showMenu(name,anchor){const popup=$('#menu-popup');popup.innerHTML='';(menuItems[name]||[]).forEach(label=>{if(label==='—'){const d=document.createElement('div');d.className='menu-divider';popup.append(d);return}const b=document.createElement('button');b.textContent=label;b.addEventListener('click',()=>{popup.hidden=true;action(label.toLowerCase().replace(/…/g,''))});popup.append(b)});popup.style.left=anchor.offsetLeft+'px';popup.hidden=false;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded',String(b===anchor)))}
function action(name){switch(name){case'console':case'hide console':$('#console-pane').hidden=!$('#console-pane').hidden;$('#console-splitter').hidden=$('#console-pane').hidden;break;case'navigator':$('#navigator').hidden=!$('#navigator').hidden;$('#nav-splitter').hidden=$('#navigator').hidden;break;case'collapse all':case'collapse-tree':expandAll(false);break;case'expand all':case'expand-tree':expandAll(true);break;case'refresh':case'refresh tabs':log('Refresh requested for the active Workbench view.');break;case'clear console':$('#console-output').innerHTML='';break;case'previous console entry':case'next console entry':case'kill console':log('Console command selected: '+name);break;case'open config':{const r=$('.tree-row[data-id="config"]');if(r)r.click();break}default:log('Workbench command selected: '+name)}setStatus(name)}
$$('.menu-trigger').forEach(b=>b.addEventListener('click',()=>showMenu(b.dataset.menu,b)));
document.addEventListener('click',e=>{if(!e.target.closest('.menu-bar')){$('#menu-popup').hidden=true;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'))}});
document.addEventListener('click',e=>{const b=e.target.closest('[data-action]');if(b)action(b.dataset.action)});
$('#quick-search').addEventListener('input',e=>{const q=e.target.value.toLowerCase();$$('.tree-row').forEach(r=>{r.hidden=q&&!r.textContent.toLowerCase().includes(q)})});
$$('.nav-tab').forEach(b=>b.addEventListener('click',()=>{$$('.nav-tab').forEach(x=>x.classList.toggle('active',x===b));log('Navigator view: '+b.textContent)}));
function resize(splitter,orientation,apply){let start=0,base=0;splitter.addEventListener('pointerdown',e=>{start=orientation==='x'?e.clientX:e.clientY;base=orientation==='x'?$('#navigator').getBoundingClientRect().width:$('#console-pane').getBoundingClientRect().height;splitter.setPointerCapture(e.pointerId)});splitter.addEventListener('pointermove',e=>{if(!splitter.hasPointerCapture(e.pointerId))return;apply(base+(orientation==='x'?e.clientX-start:start-e.clientY))});splitter.addEventListener('pointerup',e=>{if(splitter.hasPointerCapture(e.pointerId))splitter.releasePointerCapture(e.pointerId)})}
resize($('#nav-splitter'),'x',v=>$('#navigator').style.width=Math.max(170,Math.min(innerWidth*.48,v))+'px');resize($('#console-splitter'),'y',v=>$('#console-pane').style.height=Math.max(65,Math.min(innerHeight*.55,v))+'px');
log('Workbench shell ready. Waiting for Station navigation data.');log('Reference contracts loaded: Workbench, Baja UI, HX tree, IQVision theme.');
})();