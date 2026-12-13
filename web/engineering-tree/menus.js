const menuDefinitions = {
  file: {
    ru: { label:"Файл", groups:[
      {title:"Проект",items:[
        ["Новый проект…",null,"disabled","Создание Project подключается после готовности Project Store workflow."],
        ["Открыть проект…","project-open","enabled"],
        ["Закрыть проект",null,"disabled","Закрытие Project будет подключено вместе с транзакцией закрытия сессии."]
      ]},
      {title:"Данные",items:[
        ["Сохранить",null,"disabled","Сохранение конфигурации требует подключённой команды Rust Engineering API."],
        ["Сохранить как…",null,"disabled"],
        ["Импортировать…",null,"disabled"],
        ["Экспортировать…",null,"disabled"]
      ]},
      {title:"Приложение",items:[["Выход",null,"disabled"]]}
    ]},
    en: { label:"File", groups:[
      {title:"Project",items:[["New Project…",null,"disabled"],["Open Project…","project-open","enabled"],["Close Project",null,"disabled"]]},
      {title:"Data",items:[["Save",null,"disabled"],["Save As…",null,"disabled"],["Import…",null,"disabled"],["Export…",null,"disabled"]]},
      {title:"Application",items:[["Exit",null,"disabled"]]}
    ]}
  },
  edit: {
    ru:{label:"Правка",groups:[
      {title:"Изменение",items:[["Отменить",null,"disabled"],["Повторить",null,"disabled"],["Вырезать",null,"disabled"],["Копировать",null,"disabled"],["Вставить",null,"disabled"],["Удалить",null,"disabled"]]},
      {title:"Выбор",items:[["Выделить всё",null,"disabled"],["Найти объект…","search-focus","enabled"],["Настройки…",null,"disabled"]]}
    ]},
    en:{label:"Edit",groups:[
      {title:"Change",items:[["Undo",null,"disabled"],["Redo",null,"disabled"],["Cut",null,"disabled"],["Copy",null,"disabled"],["Paste",null,"disabled"],["Delete",null,"disabled"]]},
      {title:"Selection",items:[["Select All",null,"disabled"],["Find Object…","search-focus","enabled"],["Preferences…",null,"disabled"]]}
    ]}
  },
  view: {
    ru:{label:"Вид",groups:[
      {title:"Панели",items:[["Навигация","view-nav","enabled"],["Палитра","view-palette","enabled"],["Инспектор","view-inspector","disabled"],["Консоль","view-console","enabled"],["Проверка","view-validation","enabled"],["События","view-events","enabled"],["Задачи","view-jobs","enabled"]]},
      {title:"Представление",items:[["Панель свойств","view-property","enabled"],["Закрыть представление","close-view","enabled"],["Обновить дерево","project-refresh","enabled"],["Обновить Runtime","runtime-refresh","dynamic"]]}
    ]},
    en:{label:"View",groups:[
      {title:"Docks",items:[["Nav","view-nav","enabled"],["Palette","view-palette","enabled"],["Inspector","view-inspector","disabled"],["Console","view-console","enabled"],["Validation","view-validation","enabled"],["Events","view-events","enabled"],["Jobs","view-jobs","enabled"]]},
      {title:"Views",items:[["Property Sheet","view-property","enabled"],["Close View","close-view","enabled"],["Refresh Tree","project-refresh","enabled"],["Refresh Runtime","runtime-refresh","dynamic"]]}
    ]}
  },
  search: {
    ru:{label:"Поиск",groups:[
      {title:"Объекты",items:[["Найти в дереве…","search-focus","enabled"],["Следующий результат",null,"disabled"],["Предыдущий результат",null,"disabled"]]},
      {title:"Переход",items:[["Перейти к объекту…",null,"disabled"],["История поиска",null,"disabled"]]}
    ]},
    en:{label:"Search",groups:[
      {title:"Objects",items:[["Find in Tree…","search-focus","enabled"],["Next Result",null,"disabled"],["Previous Result",null,"disabled"]]},
      {title:"Navigate",items:[["Go to Object…",null,"disabled"],["Search History",null,"disabled"]]}
    ]}
  },
  bookmarks: {
    ru:{label:"Закладки",groups:[
      {title:"Закладки",items:[["Добавить выбранный объект",null,"disabled"],["Открыть закладки",null,"disabled"],["Управление закладками…",null,"disabled"]]}
    ]},
    en:{label:"Bookmarks",groups:[
      {title:"Bookmarks",items:[["Bookmark Selected Object",null,"disabled"],["Open Bookmarks",null,"disabled"],["Manage Bookmarks…",null,"disabled"]]}
    ]}
  },
  tools: {
    ru:{label:"Инструменты",groups:[
      {title:"Сеть и устройства",items:[["Обнаружить устройства","discover","dynamic"],["Менеджер драйверов",null,"disabled"],["Диагностика сети",null,"disabled"]]},
      {title:"Инженерия",items:[["Проверить конфигурацию",null,"disabled"],["Сборка Station Artifact",null,"disabled"],["Развёртывание Station",null,"disabled"],["Менеджер лицензий",null,"disabled"]]}
    ]},
    en:{label:"Tools",groups:[
      {title:"Network & Devices",items:[["Discover Devices","discover","dynamic"],["Driver Manager",null,"disabled"],["Network Diagnostics",null,"disabled"]]},
      {title:"Engineering",items:[["Validate Configuration",null,"disabled"],["Build Station Artifact",null,"disabled"],["Deploy Station",null,"disabled"],["License Manager",null,"disabled"]]}
    ]}
  },
  window: {
    ru:{label:"Окно",groups:[
      {title:"Рабочая область",items:[["Навигация","view-nav","enabled"],["Палитра","view-palette","enabled"],["Консоль","view-console","enabled"],["Проверка","view-validation","enabled"],["События","view-events","enabled"],["Задачи","view-jobs","enabled"]]},
      {title:"Управление",items:[["Следующее представление",null,"disabled"],["Предыдущее представление",null,"disabled"],["Сбросить расположение панелей",null,"disabled"]]}
    ]},
    en:{label:"Window",groups:[
      {title:"Workspace",items:[["Nav","view-nav","enabled"],["Palette","view-palette","enabled"],["Console","view-console","enabled"],["Validation","view-validation","enabled"],["Events","view-events","enabled"],["Jobs","view-jobs","enabled"]]},
      {title:"Arrange",items:[["Next View",null,"disabled"],["Previous View",null,"disabled"],["Reset Dock Layout",null,"disabled"]]}
    ]}
  },
  help: {
    ru:{label:"Справка",groups:[
      {title:"Документация",items:[["Справка Workbench",null,"disabled"],["Справочник компонентов",null,"disabled"],["Сочетания клавиш",null,"disabled"]]},
      {title:"О программе",items:[["О AVIC Engineering Workbench",null,"disabled"]]}
    ]},
    en:{label:"Help",groups:[
      {title:"Documentation",items:[["Workbench Help",null,"disabled"],["Component Reference",null,"disabled"],["Keyboard Shortcuts",null,"disabled"]]},
      {title:"About",items:[["About AVIC Engineering Workbench",null,"disabled"]]}
    ]}
  }
};

const menubar=document.getElementById("main-menubar");
const status=document.getElementById("status-message");
let activeMenu=null;
let menuLanguage=document.documentElement.lang==="en"?"en":"ru";

function menuStatus(message){if(status)status.textContent=message;}
function closeMenus(returnFocus=false){
  if(!menubar)return;
  menubar.querySelectorAll(".menu-popup").forEach(p=>{p.hidden=true;p.replaceChildren();});
  menubar.querySelectorAll(".menu-label").forEach(b=>b.setAttribute("aria-expanded","false"));
  if(returnFocus&&activeMenu)menubar.querySelector('[data-menu="'+activeMenu+'"]')?.focus();
  activeMenu=null;
}
function runMenuAction(action){
  const click=id=>document.getElementById(id)?.click();
  switch(action){
    case "project-open": document.getElementById("project-id")?.focus(); menuStatus(menuLanguage==="ru"?"Введите Project ID и нажмите «Открыть».":"Enter a Project ID and select Open."); break;
    case "project-refresh": click("reload-tree"); break;
    case "search-focus": document.getElementById("quick-search")?.focus(); menuStatus(menuLanguage==="ru"?"Введите запрос и нажмите Enter.":"Enter a query and press Enter."); break;
    case "view-nav": document.querySelector('.dock-tab[data-dock="nav"]')?.click(); break;
    case "view-palette": document.querySelector('.dock-tab[data-dock="palette"]')?.click(); break;
    case "view-console": case "view-validation": case "view-events": case "view-jobs":
      document.querySelector('.bottom-tab[data-bottom="'+action.slice(5)+'"]')?.click(); break;
    case "view-property": document.querySelector("#tree-root .tree-row.selected")?.click(); break;
    case "close-view": click("close-view"); break;
    case "runtime-refresh":
      if(document.getElementById("refresh-runtime")?.disabled){menuStatus(menuLanguage==="ru"?"Выберите Station для обновления Runtime.":"Select a Station to refresh Runtime.");}
      else click("refresh-runtime");
      break;
    case "discover": {
      const button=document.querySelector("#detail-content .discovery-action");
      if(button)button.click();
      else menuStatus(menuLanguage==="ru"?"Выберите BACnet или Modbus Driver в дереве.":"Select a BACnet or Modbus Driver in Nav.");
      break;
    }
  }
}
function renderMenu(button){
  const id=button.dataset.menu;
  const popup=button.parentElement.querySelector(".menu-popup");
  const definition=menuDefinitions[id]?.[menuLanguage];
  if(!definition)return;
  popup.replaceChildren();
  for(const group of definition.groups){
    if(popup.childElementCount){const divider=document.createElement("div");divider.className="menu-divider";popup.append(divider);}
    const heading=document.createElement("div");heading.className="menu-group-title";heading.textContent=group.title;popup.append(heading);
    for(const [label,action,state,note] of group.items){
      const item=document.createElement("button");item.type="button";item.className="menu-command";item.textContent=label;
      const enabled=state==="enabled"||(state==="dynamic"&&((action==="runtime-refresh"&&!document.getElementById("refresh-runtime")?.disabled)||(action==="discover"&&!!document.querySelector("#detail-content .discovery-action"))));
      item.disabled=!enabled;
      item.setAttribute("role","menuitem");
      if(!enabled)item.title=note||(menuLanguage==="ru"?"Команда появится после подключения соответствующего редактора или сервиса.":"Available when the corresponding editor or service is connected.");
      if(action)item.dataset.action=action;
      item.addEventListener("click",()=>{
        if(!enabled){menuStatus(note||(menuLanguage==="ru"?"Команда пока не подключена.":"Command is not connected yet."));return;}
        closeMenus();runMenuAction(action);
      });
      popup.append(item);
    }
  }
  popup.hidden=false;
  button.setAttribute("aria-expanded","true");
}
function openMenu(button){
  const id=button.dataset.menu;
  if(activeMenu===id){closeMenus();return;}
  closeMenus();
  activeMenu=id;
  renderMenu(button);
}
if(menubar){
  menubar.querySelectorAll(".menu-item").forEach(wrapper=>{
    const button=wrapper.querySelector(".menu-label");
    const popup=document.createElement("div");popup.className="menu-popup";popup.setAttribute("role","menu");popup.hidden=true;
    wrapper.append(popup);
    button.addEventListener("click",event=>{event.stopPropagation();openMenu(button);});
    button.addEventListener("keydown",event=>{
      if(event.key==="ArrowDown"||event.key==="Enter"||event.key===" "){event.preventDefault();if(activeMenu!==button.dataset.menu)openMenu(button);popup.querySelector(".menu-command:not(:disabled)")?.focus();}
      else if(event.key==="ArrowRight"||event.key==="ArrowLeft"){
        event.preventDefault();const buttons=[...menubar.querySelectorAll(".menu-label")];const index=buttons.indexOf(button);buttons[(index+(event.key==="ArrowRight"?1:buttons.length-1))%buttons.length].focus();
      }
    });
    popup.addEventListener("keydown",event=>{
      const items=[...popup.querySelectorAll(".menu-command:not(:disabled)")];const index=items.indexOf(document.activeElement);
      if(event.key==="Escape"){event.preventDefault();closeMenus(true);}
      else if(event.key==="ArrowDown"||event.key==="ArrowUp"){event.preventDefault();const next=event.key==="ArrowDown"?(index+1)%items.length:(index<=0?items.length-1:index-1);items[next]?.focus();}
      else if(event.key==="Tab")closeMenus();
    });
  });
  document.addEventListener("pointerdown",event=>{if(!event.target.closest("#main-menubar"))closeMenus();});
  document.addEventListener("keydown",event=>{if(event.key==="Escape"&&activeMenu)closeMenus(true);});
  document.getElementById("language-toggle")?.addEventListener("click",()=>{menuLanguage=menuLanguage==="ru"?"en":"ru";closeMenus();});
  new MutationObserver(()=>{menuLanguage=document.documentElement.lang==="en"?"en":"ru";closeMenus();}).observe(document.documentElement,{attributes:true,attributeFilter:["lang"]});
}
