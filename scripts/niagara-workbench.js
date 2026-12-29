(()=>{'use strict';
const $=s=>document.querySelector(s), $$=s=>[...document.querySelectorAll(s)];
const treeData=[
 {id:'station',label:'Local Station',icon:'▣',children:[
  {id:'config',label:'Config',icon:'▸',children:[
   {id:'drivers',label:'Drivers',icon:'▣',children:[
    {id:'bacnet',label:'BACnetNetwork',icon:'▤',children:[{id:'bacnet-device',label:'Device 1001',icon:'▣',children:[{id:'bacnet-points',label:'Points',icon:'▰',children:[{id:'ai1',label:'AI-1',icon:'◉'},{id:'ao1',label:'AO-1',icon:'◉'}]}]}]},
    {id:'modbus',label:'ModbusNetwork',icon:'▤',children:[{id:'modbus-device',label:'Controller 1',icon:'▣',children:[{id:'modbus-points',label:'Points',icon:'▰'}]}]}
   ]},
   {id:'services',label:'Services',icon:'▣',children:[{id:'alarm-service',label:'AlarmService',icon:'◈'},{id:'history-service',label:'HistoryService',icon:'◷'},{id:'schedule-service',label:'ScheduleService',icon:'▦'},{id:'user-service',label:'UserService',icon:'♙'}]},
   {id:'folders',label:'Files',icon:'▰'}
  ]},
  {id:'spy',label:'Spy',icon:'⌕'},
  {id:'wire-sheet',label:'Wire Sheet',icon:'⌁'},
  {id:'histories',label:'Histories',icon:'◷'},
  {id:'alarms',label:'Alarm Console',icon:'◈'}
 ]}
];
const menuItems={
 file:['New','Open…','Save','Save As…','—','Close Tab','Exit'],
 edit:['Undo','Redo','—','Cut','Copy','Paste','Delete','Select All'],
 view:['Navigator','Console','Toolbar','Status Bar','—','Refresh'],
 nav:['Back','Forward','Up One Level','Home','—','Find…'],
 tools:['Discover','Learn','Device Manager','Point Manager','—','Options…'],
 window:['Console','Navigator','Reset Layout'],
 help:['Help Contents','About AVIC Workbench']
};
function log(message){const row=document.createElement('div'),time=document.createElement('time'),span=document.createElement('span');time.textContent=new Date().toLocaleTimeString();span.textContent=message;row.append(time,span);$('#console-output').append(row);$('#console-output').scrollTop=$('#console-output').scrollHeight}
function setStatus(message){$('#status-message').textContent=message}
function renderTree(items,parent,depth=0){items.forEach(item=>{const row=document.createElement('div');row.className='tree-row';row.dataset.id=item.id;row.style.paddingLeft=(8+depth*16)+'px';row.setAttribute('role','treeitem');row.setAttribute('aria-expanded',item.children?'false':'');const toggle=document.createElement('button');toggle.className='tree-toggle';toggle.textContent=item.children?'▸':'';toggle.setAttribute('aria-label',item.children?'Expand '+item.label:'');const icon=document.createElement('span');icon.className='tree-icon';icon.textContent=item.icon;const label=document.createElement('span');label.className='tree-label';label.textContent=item.label;row.append(toggle,icon,label);parent.append(row);let childBox=null;if(item.children){childBox=document.createElement('div');childBox.className='tree-children';childBox.hidden=true;parent.append(childBox);renderTree(item.children,childBox,depth+1);toggle.addEventListener('click',e=>{e.stopPropagation();childBox.hidden=!childBox.hidden;toggle.textContent=childBox.hidden?'▸':'▾';row.setAttribute('aria-expanded',String(!childBox.hidden))})}row.addEventListener('click',()=>selectNode(item,row));});}
function selectNode(item,row){$$('.tree-row.selected').forEach(n=>n.classList.remove('selected'));row.classList.add('selected');$('#current-path').textContent=item.label;setStatus(item.label);log('Selected '+item.label);if(item.id==='station'){$('#view-host').innerHTML=$('#station-view-template')?.innerHTML||stationView()}else openObjectView(item)}
function stationView(){return '<section class="welcome-view"><div class="view-title"><div><div class="eyebrow">STATION</div><h1>Local Station</h1><p>Workbench navigation and station overview</p></div><span class="status-pill"><i></i> Running</span></div><div class="overview-grid"><article class="overview-panel"><h2>Station</h2><dl><div><dt>Name</dt><dd>Local Station</dd></div><div><dt>State</dt><dd class="state-good">Running</dd></div><div><dt>Platform</dt><dd>AVIC Host</dd></div><div><dt>Runtime</dt><dd>Station Runtime</dd></div></dl></article><article class="overview-panel"><h2>Navigation</h2><p>Select an item in the Navigator tree to open its view. Expand folders to inspect station services, drivers, devices and points.</p><button class="primary-button" data-action="open-config">Open Config</button></article><article class="overview-panel wide"><h2>Recent activity</h2><div class="empty-state">No recent station activity.</div></article></div></section>'}
function openObjectView(item){const id='tab-'+item.id;let tab=$('[data-tab="'+item.id+'"]');if(!tab){tab=document.createElement('button');tab.className='work-tab';tab.dataset.tab=item.id;tab.textContent=item.label;$('#tab-strip').append(tab);tab.addEventListener('click',()=>activateTab(item.id))}activateTab(item.id);$('#view-host').innerHTML='<section class="welcome-view"><div class="view-title"><div><div class="eyebrow">STATION OBJECT</div><h1>'+escapeHtml(item.label)+'</h1><p>'+escapeHtml(item.id)+' · Niagara-style object view</p></div></div><div class="overview-grid"><article class="overview-panel"><h2>Properties</h2><div class="empty-state">Object properties will be populated from the Station model.</div></article><article class="overview-panel"><h2>Actions</h2><div class="empty-state">Commands and views are being mapped from the Niagara module classes.</div></article></div></section>';log('Opened view: '+item.label)}
function activateTab(id){$$('.work-tab').forEach(t=>t.classList.toggle('active',t.dataset.tab===id));if(id==='station')$('#view-host').innerHTML=stationView();else{const row=$('.tree-row[data-id="'+id+'"]');if(row)$('#current-path').textContent=row.querySelector('.tree-label').textContent}}
function escapeHtml(s){return String(s).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]))}
renderTree(treeData,$('#station-tree'));
function expandAll(open){$$('.tree-children').forEach(c=>c.hidden=!open);$$('.tree-toggle').forEach(t=>{if(t.parentElement.getAttribute('aria-expanded')!=='')t.textContent=open?'▾':'▸'});$$('.tree-row[aria-expanded]').forEach(r=>{if(r.getAttribute('aria-expanded')!=='')r.setAttribute('aria-expanded',String(open))})}
function showMenu(name,anchor){const popup=$('#menu-popup');popup.innerHTML='';(menuItems[name]||[]).forEach(label=>{if(label==='—'){const d=document.createElement('div');d.className='menu-divider';popup.append(d);return}const b=document.createElement('button');b.textContent=label;b.addEventListener('click',()=>{popup.hidden=true;action(label.toLowerCase().replace(/…/g,''))});popup.append(b)});popup.style.left=anchor.offsetLeft+'px';popup.hidden=false;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded',String(b===anchor)))}
function action(name){switch(name){case'console':case'hide console':$('#console-pane').hidden=!$('#console-pane').hidden;$('#console-splitter').hidden=$('#console-pane').hidden;break;case'navigator':$('#navigator').hidden=!$('#navigator').hidden;$('#nav-splitter').hidden=$('#navigator').hidden;break;case'collapse all':case'collapse-tree':expandAll(false);break;case'expand all':case'expand-tree':expandAll(true);break;case'refresh':log('Station view refreshed.');break;case'clear console':$('#console-output').innerHTML='';break;case'discover':case'learn':log('Discover/Learn action requested. Connect the Station discovery service to execute.');break;case'open config':{const r=$('.tree-row[data-id="config"]');if(r)r.click();break}default:log('Command selected: '+name)}setStatus(name)}
$$('.menu-trigger').forEach(b=>b.addEventListener('click',()=>showMenu(b.dataset.menu,b)));
document.addEventListener('click',e=>{if(!e.target.closest('.menu-bar')){$('#menu-popup').hidden=true;$$('.menu-trigger').forEach(b=>b.setAttribute('aria-expanded','false'))}});
document.addEventListener('click',e=>{const b=e.target.closest('[data-action]');if(b)action(b.dataset.action)});
$('#quick-search').addEventListener('input',e=>{const q=e.target.value.toLowerCase();$$('.tree-row').forEach(r=>{r.hidden=q&&!r.textContent.toLowerCase().includes(q)})});
$$('.nav-tab').forEach(b=>b.addEventListener('click',()=>{$$('.nav-tab').forEach(x=>x.classList.toggle('active',x===b));log('Navigator view: '+b.textContent)}));
function resize(splitter,orientation,apply){let start=0,base=0;splitter.addEventListener('pointerdown',e=>{start=orientation==='x'?e.clientX:e.clientY;base=orientation==='x'?$('#navigator').getBoundingClientRect().width:$('#console-pane').getBoundingClientRect().height;splitter.setPointerCapture(e.pointerId)});splitter.addEventListener('pointermove',e=>{if(!splitter.hasPointerCapture(e.pointerId))return;apply(base+(orientation==='x'?e.clientX-start:start-e.clientY))});splitter.addEventListener('pointerup',e=>{if(splitter.hasPointerCapture(e.pointerId))splitter.releasePointerCapture(e.pointerId)})}
resize($('#nav-splitter'),'x',v=>$('#navigator').style.width=Math.max(170,Math.min(innerWidth*.48,v))+'px');resize($('#console-splitter'),'y',v=>$('#console-pane').style.height=Math.max(65,Math.min(innerHeight*.55,v))+'px');
log('Navigator tree loaded.');log('UI reference inventory: Workbench, Baja UI, HX tree, IQVision theme.');
})();