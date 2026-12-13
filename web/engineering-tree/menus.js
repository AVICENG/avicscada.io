const menuDefinitions = {
  file: {
    ru: { label:"Файл", groups:[
      {title:"Проект",items:[
        ["Новый проект…",null,"disabled","Создание проекта требует Project Store command API."],
        ["Открыть проект…","project-open","enabled"],
        ["Закрыть проект",null,"disabled","Закрытие проекта требует безопасного завершения Project session."],
        ["Свойства проекта",null,"disabled","Откроется после подключения Project Property Sheet."]
      ]},
      {title:"Station",items:[
        ["Создать Station",null,"disabled","Создание Station выполняется через Rust Project Store."],
        ["Открыть Station",null,"disabled","Открытие Station view будет подключено к Station workspace."],
        ["Закрыть Station",null,"disabled","Команда требует Station session lifecycle."]
      ]},
      {title:"Импорт и экспорт",items:[
        ["Импортировать конфигурацию…",null,"disabled","Импорт требует проверяемого Rust import pipeline."],
        ["Экспортировать конфигурацию…",null,"disabled","Экспорт требует Rust artifact/export command."],
        ["Создать резервную копию…",null,"disabled","Backup workflow ещё не подключён к Workbench."]
      ]},
      {title:"Сеанс",items:[["Выход из сеанса",null,"disabled","Завершение сеанса выполняется через Security Core."]]}
    ]},
    en: { label:"File", groups:[
      {title:"Project",items:[
        ["New Project…",null,"disabled","Requires the Project Store command API."],
        ["Open Project…","project-open","enabled"],
        ["Close Project",null,"disabled","Requires safe Project session shutdown."],
        ["Project Properties",null,"disabled","Project Property Sheet is not connected."]
      ]},
      {title:"Station",items:[
        ["Create Station",null,"disabled","Station creation is owned by the Rust Project Store."],
        ["Open Station",null,"disabled","Station workspace is not connected."],
        ["Close Station",null,"disabled","Requires Station session lifecycle."]
      ]},
      {title:"Import and Export",items:[
        ["Import Configuration…",null,"disabled","Requires a validated Rust import pipeline."],
        ["Export Configuration…",null,"disabled","Requires a Rust artifact/export command."],
        ["Create Backup…",null,"disabled","Backup workflow is not connected."]
      ]},
      {title:"Session",items:[["Sign Out",null,"disabled","Session termination is owned by Security Core."]]}
    ]}
  },
  edit: {
    ru:{label:"Правка",groups:[
      {title:"История изменений",items:[
        ["Отменить",null,"disabled","Undo появится вместе с транзакционной моделью команд."],
        ["Повторить",null,"disabled","Redo появится вместе с транзакционной моделью команд."]
      ]},
      {title:"Буфер обмена",items:[
        ["Вырезать",null,"disabled","Редактирование объектов пока не подключено."],
        ["Копировать",null,"disabled","Копирование конфигурационных узлов пока не подключено."],
        ["Вставить",null,"disabled","Вставка требует Rust command API и проверки прав."],
        ["Удалить",null,"disabled","Удаление требует подтверждения, revision/CAS и permission checks."]
      ]},
      {title:"Выбор и свойства",items:[
        ["Выделить всё",null,"disabled","Команда зависит от активного редактора."],
        ["Найти объект…","search-focus","enabled"],
        ["Свойства выбранного объекта","view-property","enabled"],
        ["Настройки Workbench",null,"disabled","Диалог настроек будет добавлен вместе с persistent preferences."]
      ]}
    ]},
    en:{label:"Edit",groups:[
      {title:"Change History",items:[
        ["Undo",null,"disabled","Undo requires transactional command history."],
        ["Redo",null,"disabled","Redo requires transactional command history."]
      ]},
      {title:"Clipboard",items:[
        ["Cut",null,"disabled","Object editing is not connected."],
        ["Copy",null,"disabled","Configuration-node copy is not connected."],
        ["Paste",null,"disabled","Paste requires Rust commands and permission checks."],
        ["Delete",null,"disabled","Delete requires confirmation, revision/CAS and permission checks."]
      ]},
      {title:"Selection and Properties",items:[
        ["Select All",null,"disabled","Depends on the active editor."],
        ["Find Object…","search-focus","enabled"],
        ["Selected Object Properties","view-property","enabled"],
        ["Workbench Preferences",null,"disabled","Persistent preferences dialog is not connected."]
      ]}
    ]}
  },
  view: {
    ru:{label:"Вид",groups:[
      {title:"Обзор системы",items:[[ "Все модули AVIC SCADA","workspace-modules","enabled" ]]},
      {title:"Страницы для пользователей",items:[[ "Редактор и публикация страниц","open-presentation","enabled" ]]},
      {title:"Навигация и каталоги",items:[
        ["Nav — дерево проекта","view-nav","enabled"],
        ["Palette — библиотека компонентов","view-palette","enabled"],
        ["Inspector — свойства объекта","view-inspector","enabled"]
      ]},
      {title:"Рабочие панели",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Обновление",items:[
        ["Обновить дерево","project-refresh","enabled"],
        ["Обновить Runtime","runtime-refresh","dynamic"],
        ["Закрыть текущее представление","close-view","enabled"]
      ]}
    ]},
    en:{label:"View",groups:[
      {title:"System Overview",items:[[ "All AVIC SCADA Modules","workspace-modules","enabled" ]]},
      {title:"End-user Pages",items:[[ "Page Editor & Presentation Runtime","open-presentation","enabled" ]]},
      {title:"Navigation and Catalogs",items:[
        ["Nav — Project Tree","view-nav","enabled"],
        ["Palette — Component Library","view-palette","enabled"],
        ["Inspector — Object Properties","view-inspector","enabled"]
      ]},
      {title:"Workbenches",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Refresh",items:[
        ["Refresh Tree","project-refresh","enabled"],
        ["Refresh Runtime","runtime-refresh","dynamic"],
        ["Close Current View","close-view","enabled"]
      ]}
    ]}
  },
  search: {
    ru:{label:"Поиск",groups:[
      {title:"Поиск объектов",items:[
        ["Открыть рабочую область поиска…","open-search-workspace","enabled"],
        ["Найти в дереве…","search-focus","enabled"],
        ["Найти по имени или части имени",null,"disabled","Расширенный поиск появится после подключения фильтров Rust Tree Search."],
        ["Найти по типу объекта",null,"disabled","Фильтр типов ещё не опубликован в Tree Search API."],
        ["Найти по Node ID",null,"disabled","Поиск по ID будет добавлен в расширенный поиск."]
      ]},
      {title:"Навигация по результатам",items:[
        ["Следующий результат","next-search-result","enabled"],
        ["Предыдущий результат","previous-search-result","enabled"],
        ["Очистить поиск","clear-search","enabled"]
      ]}
    ]},
    en:{label:"Search",groups:[
      {title:"Find Objects",items:[
        ["Open Search Workspace…","open-search-workspace","enabled"],
        ["Find in Tree…","search-focus","enabled"],
        ["Find by Name",null,"disabled","Advanced filters are not exposed by the Rust Tree Search API yet."],
        ["Find by Object Type",null,"disabled","Object-type filtering is not exposed yet."],
        ["Find by Node ID",null,"disabled","ID search belongs to the advanced search workflow."]
      ]},
      {title:"Search Results",items:[
        ["Next Result","next-search-result","enabled"],
        ["Previous Result","previous-search-result","enabled"],
        ["Clear Search","clear-search","enabled"]
      ]}
    ]}
  },
  bookmarks: {
    ru:{label:"Закладки",groups:[
      {title:"Объекты",items:[
        ["Добавить выбранный объект",null,"disabled","Закладки требуют persistent user preferences."],
        ["Добавить текущий путь",null,"disabled","Закладки путей ещё не реализованы."]
      ]},
      {title:"Управление",items:[
        ["Открыть закладки",null,"disabled","Панель закладок ещё не реализована."],
        ["Управление закладками…",null,"disabled","Управление закладками требует пользовательского хранилища."]
      ]}
    ]},
    en:{label:"Bookmarks",groups:[
      {title:"Objects",items:[
        ["Bookmark Selected Object",null,"disabled","Bookmarks require persistent user preferences."],
        ["Bookmark Current Path",null,"disabled","Path bookmarks are not implemented."]
      ]},
      {title:"Manage",items:[
        ["Open Bookmarks",null,"disabled","Bookmarks panel is not implemented."],
        ["Manage Bookmarks…",null,"disabled","Requires user-scoped bookmark storage."]
      ]}
    ]}
  },
  tools: {
    ru:{label:"Инструменты",groups:[
      {title:"Сеть и драйверы",items:[
        ["Обнаружить устройства…","discover","dynamic"],
        ["Менеджер драйверов","open-network","enabled"],
        ["BACnet/IP",null,"disabled","Откройте BACnet/IP Driver в дереве для доступных действий."],
        ["BACnet MS/TP",null,"disabled","MS/TP требует отдельного serial-port lease workflow."],
        ["Modbus TCP",null,"disabled","Откройте Modbus TCP Driver в дереве для доступных действий."],
        ["Modbus RTU",null,"disabled","RTU требует подтверждённого serial-port lease workflow."],
        ["Служба последовательных портов","open-serial-service","enabled"],
        ["Пакетные задания / Batch Jobs","open-batch-jobs","enabled"]
      ]},
      {title:"Инженерные редакторы",items:[
        ["FBD / Wire Sheet","open-fbd","enabled"],
        ["Program Editor","open-program","enabled"],
        ["Graphics / Mnemoschemes","open-graphics","enabled"],
const menuDefinitions = {
  file: {
    ru: { label:"Файл", groups:[
      {title:"Проект",items:[
        ["Новый проект…",null,"disabled","Создание проекта требует Project Store command API."],
        ["Открыть проект…","project-open","enabled"],
        ["Закрыть проект",null,"disabled","Закрытие проекта требует безопасного завершения Project session."],
        ["Свойства проекта",null,"disabled","Откроется после подключения Project Property Sheet."]
      ]},
      {title:"Station",items:[
        ["Создать Station",null,"disabled","Создание Station выполняется через Rust Project Store."],
        ["Открыть Station",null,"disabled","Открытие Station view будет подключено к Station workspace."],
        ["Закрыть Station",null,"disabled","Команда требует Station session lifecycle."]
      ]},
      {title:"Импорт и экспорт",items:[
        ["Импортировать конфигурацию…",null,"disabled","Импорт требует проверяемого Rust import pipeline."],
        ["Экспортировать конфигурацию…",null,"disabled","Экспорт требует Rust artifact/export command."],
        ["Создать резервную копию…",null,"disabled","Backup workflow ещё не подключён к Workbench."]
      ]},
      {title:"Сеанс",items:[["Выход из сеанса",null,"disabled","Завершение сеанса выполняется через Security Core."]]}
    ]},
    en: { label:"File", groups:[
      {title:"Project",items:[
        ["New Project…",null,"disabled","Requires the Project Store command API."],
        ["Open Project…","project-open","enabled"],
        ["Close Project",null,"disabled","Requires safe Project session shutdown."],
        ["Project Properties",null,"disabled","Project Property Sheet is not connected."]
      ]},
      {title:"Station",items:[
        ["Create Station",null,"disabled","Station creation is owned by the Rust Project Store."],
        ["Open Station",null,"disabled","Station workspace is not connected."],
        ["Close Station",null,"disabled","Requires Station session lifecycle."]
      ]},
      {title:"Import and Export",items:[
        ["Import Configuration…",null,"disabled","Requires a validated Rust import pipeline."],
        ["Export Configuration…",null,"disabled","Requires a Rust artifact/export command."],
        ["Create Backup…",null,"disabled","Backup workflow is not connected."]
      ]},
      {title:"Session",items:[["Sign Out",null,"disabled","Session termination is owned by Security Core."]]}
    ]}
  },
  edit: {
    ru:{label:"Правка",groups:[
      {title:"История изменений",items:[
        ["Отменить",null,"disabled","Undo появится вместе с транзакционной моделью команд."],
        ["Повторить",null,"disabled","Redo появится вместе с транзакционной моделью команд."]
      ]},
      {title:"Буфер обмена",items:[
        ["Вырезать",null,"disabled","Редактирование объектов пока не подключено."],
        ["Копировать",null,"disabled","Копирование конфигурационных узлов пока не подключено."],
        ["Вставить",null,"disabled","Вставка требует Rust command API и проверки прав."],
        ["Удалить",null,"disabled","Удаление требует подтверждения, revision/CAS и permission checks."]
      ]},
      {title:"Выбор и свойства",items:[
        ["Выделить всё",null,"disabled","Команда зависит от активного редактора."],
        ["Найти объект…","search-focus","enabled"],
        ["Свойства выбранного объекта","view-property","enabled"],
        ["Настройки Workbench",null,"disabled","Диалог настроек будет добавлен вместе с persistent preferences."]
      ]}
    ]},
    en:{label:"Edit",groups:[
      {title:"Change History",items:[
        ["Undo",null,"disabled","Undo requires transactional command history."],
        ["Redo",null,"disabled","Redo requires transactional command history."]
      ]},
      {title:"Clipboard",items:[
        ["Cut",null,"disabled","Object editing is not connected."],
        ["Copy",null,"disabled","Configuration-node copy is not connected."],
        ["Paste",null,"disabled","Paste requires Rust commands and permission checks."],
        ["Delete",null,"disabled","Delete requires confirmation, revision/CAS and permission checks."]
      ]},
      {title:"Selection and Properties",items:[
        ["Select All",null,"disabled","Depends on the active editor."],
        ["Find Object…","search-focus","enabled"],
        ["Selected Object Properties","view-property","enabled"],
        ["Workbench Preferences",null,"disabled","Persistent preferences dialog is not connected."]
      ]}
    ]}
  },
  view: {
    ru:{label:"Вид",groups:[
      {title:"Обзор системы",items:[[ "Все модули AVIC SCADA","workspace-modules","enabled" ]]},
      {title:"Навигация и каталоги",items:[
        ["Nav — дерево проекта","view-nav","enabled"],
        ["Palette — библиотека компонентов","view-palette","enabled"],
        ["Inspector — свойства объекта","view-inspector","enabled"]
      ]},
      {title:"Рабочие панели",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Обновление",items:[
        ["Обновить дерево","project-refresh","enabled"],
        ["Обновить Runtime","runtime-refresh","dynamic"],
        ["Закрыть текущее представление","close-view","enabled"]
      ]}
    ]},
    en:{label:"View",groups:[
      {title:"System Overview",items:[[ "All AVIC SCADA Modules","workspace-modules","enabled" ]]},
      {title:"Navigation and Catalogs",items:[
        ["Nav — Project Tree","view-nav","enabled"],
        ["Palette — Component Library","view-palette","enabled"],
        ["Inspector — Object Properties","view-inspector","enabled"]
      ]},
      {title:"Workbenches",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Refresh",items:[
        ["Refresh Tree","project-refresh","enabled"],
        ["Refresh Runtime","runtime-refresh","dynamic"],
        ["Close Current View","close-view","enabled"]
      ]}
    ]}
  },
  search: {
    ru:{label:"Поиск",groups:[
      {title:"Поиск объектов",items:[
        ["Открыть рабочую область поиска…","open-search-workspace","enabled"],
        ["Найти в дереве…","search-focus","enabled"],
        ["Найти по имени или части имени",null,"disabled","Расширенный поиск появится после подключения фильтров Rust Tree Search."],
        ["Найти по типу объекта",null,"disabled","Фильтр типов ещё не опубликован в Tree Search API."],
        ["Найти по Node ID",null,"disabled","Поиск по ID будет добавлен в расширенный поиск."]
      ]},
      {title:"Навигация по результатам",items:[
        ["Следующий результат","next-search-result","enabled"],
        ["Предыдущий результат","previous-search-result","enabled"],
        ["Очистить поиск","clear-search","enabled"]
      ]}
    ]},
    en:{label:"Search",groups:[
      {title:"Find Objects",items:[
        ["Open Search Workspace…","open-search-workspace","enabled"],
        ["Find in Tree…","search-focus","enabled"],
        ["Find by Name",null,"disabled","Advanced filters are not exposed by the Rust Tree Search API yet."],
        ["Find by Object Type",null,"disabled","Object-type filtering is not exposed yet."],
        ["Find by Node ID",null,"disabled","ID search belongs to the advanced search workflow."]
      ]},
      {title:"Search Results",items:[
        ["Next Result","next-search-result","enabled"],
        ["Previous Result","previous-search-result","enabled"],
        ["Clear Search","clear-search","enabled"]
      ]}
    ]}
  },
  bookmarks: {
    ru:{label:"Закладки",groups:[
      {title:"Объекты",items:[
        ["Добавить выбранный объект",null,"disabled","Закладки требуют persistent user preferences."],
        ["Добавить текущий путь",null,"disabled","Закладки путей ещё не реализованы."]
      ]},
      {title:"Управление",items:[
        ["Открыть закладки",null,"disabled","Панель закладок ещё не реализована."],
        ["Управление закладками…",null,"disabled","Управление закладками требует пользовательского хранилища."]
      ]}
    ]},
    en:{label:"Bookmarks",groups:[
      {title:"Objects",items:[
        ["Bookmark Selected Object",null,"disabled","Bookmarks require persistent user preferences."],
        ["Bookmark Current Path",null,"disabled","Path bookmarks are not implemented."]
      ]},
      {title:"Manage",items:[
        ["Open Bookmarks",null,"disabled","Bookmarks panel is not implemented."],
        ["Manage Bookmarks…",null,"disabled","Requires user-scoped bookmark storage."]
      ]}
    ]}
  },
  tools: {
    ru:{label:"Инструменты",groups:[
      {title:"Сеть и драйверы",items:[
        ["Обнаружить устройства…","discover","dynamic"],
        ["Менеджер драйверов","open-network","enabled"],
        ["BACnet/IP",null,"disabled","Откройте BACnet/IP Driver в дереве для доступных действий."],
        ["BACnet MS/TP",null,"disabled","MS/TP требует отдельного serial-port lease workflow."],
        ["Modbus TCP",null,"disabled","Откройте Modbus TCP Driver в дереве для доступных действий."],
        ["Modbus RTU",null,"disabled","RTU требует подтверждённого serial-port lease workflow."],
        ["Служба последовательных портов","open-serial-service","enabled"],
        ["Пакетные задания / Batch Jobs","open-batch-jobs","enabled"]
      ]},
      {title:"Инженерные редакторы",items:[
        ["FBD / Wire Sheet","open-fbd","enabled"],
        ["Program Editor","open-program","enabled"],
        ["Graphics / Mnemoschemes","open-graphics","enabled"],
        ["Query / Data Explorer","open-query","enabled"],
        ["BQL / Query Language","open-bql","enabled"],
        ["Query Table","open-query-table","enabled"],
        ["Smart Table / CSV / PDF","open-smart-table","enabled"],
        ["Raster Images","open-raster","enabled"],
        ["Поиск","open-search","enabled"],
        ["System Database","open-system-db","enabled"],
        ["System Index Service","open-system-index","enabled"],
        ["Монитор системы","open-system-monitor","enabled"],
        ["Словарь тегов","open-tag-dictionary","enabled"],
        ["Шаблоны / Установка приложения","open-templates","enabled"],
        ["Trends / Histories","open-history","enabled"],
        ["Schedules","open-schedules","enabled"],
        ["Alarms / Events","open-alarms","enabled"]
      ]},
      {title:"Контроль и эксплуатация",items:[
        ["Проверить конфигурацию",null,"disabled","Validation command ещё не подключена."],
        ["Собрать Station Artifact",null,"disabled","Artifact build command ещё не подключена."],
        ["Развернуть Station","open-deployment","enabled"],
        ["Пользователи и роли","open-security","enabled"],
        ["Менеджер лицензий","open-licensing","enabled"]
      ]}
    ]},
    en:{label:"Tools",groups:[
      {title:"Network and Drivers",items:[
        ["Discover Devices…","discover","dynamic"],
        ["Driver Manager","open-network","enabled"],
        ["BACnet/IP",null,"disabled","Select a BACnet/IP Driver in Nav for available actions."],
        ["BACnet MS/TP",null,"disabled","MS/TP requires a dedicated serial-port lease workflow."],
        ["Modbus TCP",null,"disabled","Select a Modbus TCP Driver in Nav for available actions."],
        ["Modbus RTU",null,"disabled","RTU requires a verified serial-port lease workflow."],
        ["Serial Port Service","open-serial-service","enabled"]
      ]},
      {title:"Engineering Editors",items:[
        ["FBD / Wire Sheet","open-fbd","enabled"],
        ["Program Editor","open-program","enabled"],
        ["Graphics / Mnemoschemes","open-graphics","enabled"],
const menuDefinitions = {
  file: {
    ru: { label:"Файл", groups:[
      {title:"Проект",items:[
        ["Новый проект…",null,"disabled","Создание проекта требует Project Store command API."],
        ["Открыть проект…","project-open","enabled"],
        ["Закрыть проект",null,"disabled","Закрытие проекта требует безопасного завершения Project session."],
        ["Свойства проекта",null,"disabled","Откроется после подключения Project Property Sheet."]
      ]},
      {title:"Station",items:[
        ["Создать Station",null,"disabled","Создание Station выполняется через Rust Project Store."],
        ["Открыть Station",null,"disabled","Открытие Station view будет подключено к Station workspace."],
        ["Закрыть Station",null,"disabled","Команда требует Station session lifecycle."]
      ]},
      {title:"Импорт и экспорт",items:[
        ["Импортировать конфигурацию…",null,"disabled","Импорт требует проверяемого Rust import pipeline."],
        ["Экспортировать конфигурацию…",null,"disabled","Экспорт требует Rust artifact/export command."],
        ["Создать резервную копию…",null,"disabled","Backup workflow ещё не подключён к Workbench."]
      ]},
      {title:"Сеанс",items:[["Выход из сеанса",null,"disabled","Завершение сеанса выполняется через Security Core."]]}
    ]},
    en: { label:"File", groups:[
      {title:"Project",items:[
        ["New Project…",null,"disabled","Requires the Project Store command API."],
        ["Open Project…","project-open","enabled"],
        ["Close Project",null,"disabled","Requires safe Project session shutdown."],
        ["Project Properties",null,"disabled","Project Property Sheet is not connected."]
      ]},
      {title:"Station",items:[
        ["Create Station",null,"disabled","Station creation is owned by the Rust Project Store."],
        ["Open Station",null,"disabled","Station workspace is not connected."],
        ["Close Station",null,"disabled","Requires Station session lifecycle."]
      ]},
      {title:"Import and Export",items:[
        ["Import Configuration…",null,"disabled","Requires a validated Rust import pipeline."],
        ["Export Configuration…",null,"disabled","Requires a Rust artifact/export command."],
        ["Create Backup…",null,"disabled","Backup workflow is not connected."]
      ]},
      {title:"Session",items:[["Sign Out",null,"disabled","Session termination is owned by Security Core."]]}
    ]}
  },
  edit: {
    ru:{label:"Правка",groups:[
      {title:"История изменений",items:[
        ["Отменить",null,"disabled","Undo появится вместе с транзакционной моделью команд."],
        ["Повторить",null,"disabled","Redo появится вместе с транзакционной моделью команд."]
      ]},
      {title:"Буфер обмена",items:[
        ["Вырезать",null,"disabled","Редактирование объектов пока не подключено."],
        ["Копировать",null,"disabled","Копирование конфигурационных узлов пока не подключено."],
        ["Вставить",null,"disabled","Вставка требует Rust command API и проверки прав."],
        ["Удалить",null,"disabled","Удаление требует подтверждения, revision/CAS и permission checks."]
      ]},
      {title:"Выбор и свойства",items:[
        ["Выделить всё",null,"disabled","Команда зависит от активного редактора."],
        ["Найти объект…","search-focus","enabled"],
        ["Свойства выбранного объекта","view-property","enabled"],
        ["Настройки Workbench",null,"disabled","Диалог настроек будет добавлен вместе с persistent preferences."]
      ]}
    ]},
    en:{label:"Edit",groups:[
      {title:"Change History",items:[
        ["Undo",null,"disabled","Undo requires transactional command history."],
        ["Redo",null,"disabled","Redo requires transactional command history."]
      ]},
      {title:"Clipboard",items:[
        ["Cut",null,"disabled","Object editing is not connected."],
        ["Copy",null,"disabled","Configuration-node copy is not connected."],
        ["Paste",null,"disabled","Paste requires Rust commands and permission checks."],
        ["Delete",null,"disabled","Delete requires confirmation, revision/CAS and permission checks."]
      ]},
      {title:"Selection and Properties",items:[
        ["Select All",null,"disabled","Depends on the active editor."],
        ["Find Object…","search-focus","enabled"],
        ["Selected Object Properties","view-property","enabled"],
        ["Workbench Preferences",null,"disabled","Persistent preferences dialog is not connected."]
      ]}
    ]}
  },
  view: {
    ru:{label:"Вид",groups:[
      {title:"Обзор системы",items:[[ "Все модули AVIC SCADA","workspace-modules","enabled" ]]},
      {title:"Навигация и каталоги",items:[
        ["Nav — дерево проекта","view-nav","enabled"],
        ["Palette — библиотека компонентов","view-palette","enabled"],
        ["Inspector — свойства объекта","view-inspector","enabled"]
      ]},
      {title:"Рабочие панели",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Обновление",items:[
        ["Обновить дерево","project-refresh","enabled"],
        ["Обновить Runtime","runtime-refresh","dynamic"],
        ["Закрыть текущее представление","close-view","enabled"]
      ]}
    ]},
    en:{label:"View",groups:[
      {title:"System Overview",items:[[ "All AVIC SCADA Modules","workspace-modules","enabled" ]]},
      {title:"Navigation and Catalogs",items:[
        ["Nav — Project Tree","view-nav","enabled"],
        ["Palette — Component Library","view-palette","enabled"],
        ["Inspector — Object Properties","view-inspector","enabled"]
      ]},
      {title:"Workbenches",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Refresh",items:[
        ["Refresh Tree","project-refresh","enabled"],
        ["Refresh Runtime","runtime-refresh","dynamic"],
        ["Close Current View","close-view","enabled"]
      ]}
    ]}
  },
  search: {
    ru:{label:"Поиск",groups:[
      {title:"Поиск объектов",items:[
        ["Открыть рабочую область поиска…","open-search-workspace","enabled"],
        ["Найти в дереве…","search-focus","enabled"],
        ["Найти по имени или части имени",null,"disabled","Расширенный поиск появится после подключения фильтров Rust Tree Search."],
        ["Найти по типу объекта",null,"disabled","Фильтр типов ещё не опубликован в Tree Search API."],
        ["Найти по Node ID",null,"disabled","Поиск по ID будет добавлен в расширенный поиск."]
      ]},
      {title:"Навигация по результатам",items:[
        ["Следующий результат","next-search-result","enabled"],
        ["Предыдущий результат","previous-search-result","enabled"],
        ["Очистить поиск","clear-search","enabled"]
      ]}
    ]},
    en:{label:"Search",groups:[
      {title:"Find Objects",items:[
        ["Open Search Workspace…","open-search-workspace","enabled"],
        ["Find in Tree…","search-focus","enabled"],
        ["Find by Name",null,"disabled","Advanced filters are not exposed by the Rust Tree Search API yet."],
        ["Find by Object Type",null,"disabled","Object-type filtering is not exposed yet."],
        ["Find by Node ID",null,"disabled","ID search belongs to the advanced search workflow."]
      ]},
      {title:"Search Results",items:[
        ["Next Result","next-search-result","enabled"],
        ["Previous Result","previous-search-result","enabled"],
        ["Clear Search","clear-search","enabled"]
      ]}
    ]}
  },
  bookmarks: {
    ru:{label:"Закладки",groups:[
      {title:"Объекты",items:[
        ["Добавить выбранный объект",null,"disabled","Закладки требуют persistent user preferences."],
        ["Добавить текущий путь",null,"disabled","Закладки путей ещё не реализованы."]
      ]},
      {title:"Управление",items:[
        ["Открыть закладки",null,"disabled","Панель закладок ещё не реализована."],
        ["Управление закладками…",null,"disabled","Управление закладками требует пользовательского хранилища."]
      ]}
    ]},
    en:{label:"Bookmarks",groups:[
      {title:"Objects",items:[
        ["Bookmark Selected Object",null,"disabled","Bookmarks require persistent user preferences."],
        ["Bookmark Current Path",null,"disabled","Path bookmarks are not implemented."]
      ]},
      {title:"Manage",items:[
        ["Open Bookmarks",null,"disabled","Bookmarks panel is not implemented."],
        ["Manage Bookmarks…",null,"disabled","Requires user-scoped bookmark storage."]
      ]}
    ]}
  },
  tools: {
    ru:{label:"Инструменты",groups:[
      {title:"Сеть и драйверы",items:[
        ["Обнаружить устройства…","discover","dynamic"],
        ["Менеджер драйверов","open-network","enabled"],
        ["BACnet/IP",null,"disabled","Откройте BACnet/IP Driver в дереве для доступных действий."],
        ["BACnet MS/TP",null,"disabled","MS/TP требует отдельного serial-port lease workflow."],
        ["Modbus TCP",null,"disabled","Откройте Modbus TCP Driver в дереве для доступных действий."],
        ["Modbus RTU",null,"disabled","RTU требует подтверждённого serial-port lease workflow."],
        ["Служба последовательных портов","open-serial-service","enabled"],
        ["Пакетные задания / Batch Jobs","open-batch-jobs","enabled"]
      ]},
      {title:"Инженерные редакторы",items:[
        ["FBD / Wire Sheet","open-fbd","enabled"],
        ["Program Editor","open-program","enabled"],
        ["Graphics / Mnemoschemes","open-graphics","enabled"],
const menuDefinitions = {
  file: {
    ru: { label:"Файл", groups:[
      {title:"Проект",items:[
        ["Новый проект…",null,"disabled","Создание проекта требует Project Store command API."],
        ["Открыть проект…","project-open","enabled"],
        ["Закрыть проект",null,"disabled","Закрытие проекта требует безопасного завершения Project session."],
        ["Свойства проекта",null,"disabled","Откроется после подключения Project Property Sheet."]
      ]},
      {title:"Station",items:[
        ["Создать Station",null,"disabled","Создание Station выполняется через Rust Project Store."],
        ["Открыть Station",null,"disabled","Открытие Station view будет подключено к Station workspace."],
        ["Закрыть Station",null,"disabled","Команда требует Station session lifecycle."]
      ]},
      {title:"Импорт и экспорт",items:[
        ["Импортировать конфигурацию…",null,"disabled","Импорт требует проверяемого Rust import pipeline."],
        ["Экспортировать конфигурацию…",null,"disabled","Экспорт требует Rust artifact/export command."],
        ["Создать резервную копию…",null,"disabled","Backup workflow ещё не подключён к Workbench."]
      ]},
      {title:"Сеанс",items:[["Выход из сеанса",null,"disabled","Завершение сеанса выполняется через Security Core."]]}
    ]},
    en: { label:"File", groups:[
      {title:"Project",items:[
        ["New Project…",null,"disabled","Requires the Project Store command API."],
        ["Open Project…","project-open","enabled"],
        ["Close Project",null,"disabled","Requires safe Project session shutdown."],
        ["Project Properties",null,"disabled","Project Property Sheet is not connected."]
      ]},
      {title:"Station",items:[
        ["Create Station",null,"disabled","Station creation is owned by the Rust Project Store."],
        ["Open Station",null,"disabled","Station workspace is not connected."],
        ["Close Station",null,"disabled","Requires Station session lifecycle."]
      ]},
      {title:"Import and Export",items:[
        ["Import Configuration…",null,"disabled","Requires a validated Rust import pipeline."],
        ["Export Configuration…",null,"disabled","Requires a Rust artifact/export command."],
        ["Create Backup…",null,"disabled","Backup workflow is not connected."]
      ]},
      {title:"Session",items:[["Sign Out",null,"disabled","Session termination is owned by Security Core."]]}
    ]}
  },
  edit: {
    ru:{label:"Правка",groups:[
      {title:"История изменений",items:[
        ["Отменить",null,"disabled","Undo появится вместе с транзакционной моделью команд."],
        ["Повторить",null,"disabled","Redo появится вместе с транзакционной моделью команд."]
      ]},
      {title:"Буфер обмена",items:[
        ["Вырезать",null,"disabled","Редактирование объектов пока не подключено."],
        ["Копировать",null,"disabled","Копирование конфигурационных узлов пока не подключено."],
        ["Вставить",null,"disabled","Вставка требует Rust command API и проверки прав."],
        ["Удалить",null,"disabled","Удаление требует подтверждения, revision/CAS и permission checks."]
      ]},
      {title:"Выбор и свойства",items:[
        ["Выделить всё",null,"disabled","Команда зависит от активного редактора."],
        ["Найти объект…","search-focus","enabled"],
        ["Свойства выбранного объекта","view-property","enabled"],
        ["Настройки Workbench",null,"disabled","Диалог настроек будет добавлен вместе с persistent preferences."]
      ]}
    ]},
    en:{label:"Edit",groups:[
      {title:"Change History",items:[
        ["Undo",null,"disabled","Undo requires transactional command history."],
        ["Redo",null,"disabled","Redo requires transactional command history."]
      ]},
      {title:"Clipboard",items:[
        ["Cut",null,"disabled","Object editing is not connected."],
        ["Copy",null,"disabled","Configuration-node copy is not connected."],
        ["Paste",null,"disabled","Paste requires Rust commands and permission checks."],
        ["Delete",null,"disabled","Delete requires confirmation, revision/CAS and permission checks."]
      ]},
      {title:"Selection and Properties",items:[
        ["Select All",null,"disabled","Depends on the active editor."],
        ["Find Object…","search-focus","enabled"],
        ["Selected Object Properties","view-property","enabled"],
        ["Workbench Preferences",null,"disabled","Persistent preferences dialog is not connected."]
      ]}
    ]}
  },
  view: {
    ru:{label:"Вид",groups:[
      {title:"Обзор системы",items:[[ "Все модули AVIC SCADA","workspace-modules","enabled" ]]},
      {title:"Навигация и каталоги",items:[
        ["Nav — дерево проекта","view-nav","enabled"],
        ["Palette — библиотека компонентов","view-palette","enabled"],
        ["Inspector — свойства объекта","view-inspector","enabled"]
      ]},
      {title:"Рабочие панели",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Обновление",items:[
        ["Обновить дерево","project-refresh","enabled"],
        ["Обновить Runtime","runtime-refresh","dynamic"],
        ["Закрыть текущее представление","close-view","enabled"]
      ]}
    ]},
    en:{label:"View",groups:[
      {title:"System Overview",items:[[ "All AVIC SCADA Modules","workspace-modules","enabled" ]]},
      {title:"Navigation and Catalogs",items:[
        ["Nav — Project Tree","view-nav","enabled"],
        ["Palette — Component Library","view-palette","enabled"],
        ["Inspector — Object Properties","view-inspector","enabled"]
      ]},
      {title:"Workbenches",items:[
        ["Property Sheet","view-property","enabled"],
        ["Console","view-console","enabled"],
        ["Validation","view-validation","enabled"],
        ["Events","view-events","enabled"],
        ["Jobs","view-jobs","enabled"]
      ]},
      {title:"Refresh",items:[
        ["Refresh Tree","project-refresh","enabled"],
        ["Refresh Runtime","runtime-refresh","dynamic"],
        ["Close Current View","close-view","enabled"]
      ]}
    ]}
  },
  search: {
    ru:{label:"Поиск",groups:[
      {title:"Поиск объектов",items:[
        ["Открыть рабочую область поиска…","open-search-workspace","enabled"],
        ["Найти в дереве…","search-focus","enabled"],
        ["Найти по имени или части имени",null,"disabled","Расширенный поиск появится после подключения фильтров Rust Tree Search."],
        ["Найти по типу объекта",null,"disabled","Фильтр типов ещё не опубликован в Tree Search API."],
        ["Найти по Node ID",null,"disabled","Поиск по ID будет добавлен в расширенный поиск."]
      ]},
      {title:"Навигация по результатам",items:[
        ["Следующий результат","next-search-result","enabled"],
        ["Предыдущий результат","previous-search-result","enabled"],
        ["Очистить поиск","clear-search","enabled"]
      ]}
    ]},
    en:{label:"Search",groups:[
      {title:"Find Objects",items:[
        ["Open Search Workspace…","open-search-workspace","enabled"],
        ["Find in Tree…","search-focus","enabled"],
        ["Find by Name",null,"disabled","Advanced filters are not exposed by the Rust Tree Search API yet."],
        ["Find by Object Type",null,"disabled","Object-type filtering is not exposed yet."],
        ["Find by Node ID",null,"disabled","ID search belongs to the advanced search workflow."]
      ]},
      {title:"Search Results",items:[
        ["Next Result","next-search-result","enabled"],
        ["Previous Result","previous-search-result","enabled"],
        ["Clear Search","clear-search","enabled"]
      ]}
    ]}
  },
  bookmarks: {
    ru:{label:"Закладки",groups:[
      {title:"Объекты",items:[
        ["Добавить выбранный объект",null,"disabled","Закладки требуют persistent user preferences."],
        ["Добавить текущий путь",null,"disabled","Закладки путей ещё не реализованы."]
      ]},
      {title:"Управление",items:[
        ["Открыть закладки",null,"disabled","Панель закладок ещё не реализована."],
        ["Управление закладками…",null,"disabled","Управление закладками требует пользовательского хранилища."]
      ]}
    ]},
    en:{label:"Bookmarks",groups:[
      {title:"Objects",items:[
        ["Bookmark Selected Object",null,"disabled","Bookmarks require persistent user preferences."],
        ["Bookmark Current Path",null,"disabled","Path bookmarks are not implemented."]
      ]},
      {title:"Manage",items:[
        ["Open Bookmarks",null,"disabled","Bookmarks panel is not implemented."],
        ["Manage Bookmarks…",null,"disabled","Requires user-scoped bookmark storage."]
      ]}
    ]}
  },
  tools: {
    ru:{label:"Инструменты",groups:[
      {title:"Сеть и драйверы",items:[
        ["Обнаружить устройства…","discover","dynamic"],
        ["Менеджер драйверов","open-network","enabled"],
        ["BACnet/IP",null,"disabled","Откройте BACnet/IP Driver в дереве для доступных действий."],
        ["BACnet MS/TP",null,"disabled","MS/TP требует отдельного serial-port lease workflow."],
        ["Modbus TCP",null,"disabled","Откройте Modbus TCP Driver в дереве для доступных действий."],
        ["Modbus RTU",null,"disabled","RTU требует подтверждённого serial-port lease workflow."],
        ["Служба последовательных портов","open-serial-service","enabled"],
        ["Пакетные задания / Batch Jobs","open-batch-jobs","enabled"]
      ]},
      {title:"Инженерные редакторы",items:[
        ["FBD / Wire Sheet","open-fbd","enabled"],
        ["Program Editor","open-program","enabled"],
        ["Graphics / Mnemoschemes","open-graphics","enabled"],
        ["Query / Data Explorer","open-query","enabled"],
        ["BQL / Query Language","open-bql","enabled"],
        ["Query Table","open-query-table","enabled"],
        ["Smart Table / CSV / PDF","open-smart-table","enabled"],
        ["Raster Images","open-raster","enabled"],
        ["Поиск","open-search","enabled"],
        ["System Database","open-system-db","enabled"],
        ["System Index Service","open-system-index","enabled"],
        ["Монитор системы","open-system-monitor","enabled"],
        ["Словарь тегов","open-tag-dictionary","enabled"],
        ["Шаблоны / Установка приложения","open-templates","enabled"],
        ["Trends / Histories","open-history","enabled"],
        ["Schedules","open-schedules","enabled"],
        ["Alarms / Events","open-alarms","enabled"]
      ]},
      {title:"Контроль и эксплуатация",items:[
        ["Проверить конфигурацию",null,"disabled","Validation command ещё не подключена."],
        ["Собрать Station Artifact",null,"disabled","Artifact build command ещё не подключена."],
        ["Развернуть Station","open-deployment","enabled"],
        ["Пользователи и роли","open-security","enabled"],
        ["Менеджер лицензий","open-licensing","enabled"]
      ]}
    ]},
    en:{label:"Tools",groups:[
      {title:"Network and Drivers",items:[
        ["Discover Devices…","discover","dynamic"],
        ["Driver Manager","open-network","enabled"],
        ["BACnet/IP",null,"disabled","Select a BACnet/IP Driver in Nav for available actions."],
        ["BACnet MS/TP",null,"disabled","MS/TP requires a dedicated serial-port lease workflow."],
        ["Modbus TCP",null,"disabled","Select a Modbus TCP Driver in Nav for available actions."],
        ["Modbus RTU",null,"disabled","RTU requires a verified serial-port lease workflow."],
        ["Serial Port Service","open-serial-service","enabled"]
      ]},
      {title:"Engineering Editors",items:[
        ["FBD / Wire Sheet","open-fbd","enabled"],
        ["Program Editor","open-program","enabled"],
        ["Graphics / Mnemoschemes","open-graphics","enabled"],
        ["Query / Data Explorer","open-query","enabled"],
        ["BQL / Query Language","open-bql","enabled"],
        ["Query Table","open-query-table","enabled"],
        ["Smart Table / CSV / PDF","open-smart-table","enabled"],
        ["Raster Images","open-raster","enabled"],
        ["Search","open-search","enabled"],
        ["System Index Service","open-system-index","enabled"],
        ["System Monitor","open-system-monitor","enabled"],
        ["Tag Dictionary","open-tag-dictionary","enabled"],
        ["Templates / Application Templates","open-templates","enabled"],
        ["Batch Jobs / Device Network Jobs","open-batch-jobs","enabled"],
        ["Trends / Histories","open-history","enabled"],
        ["Schedules","open-schedules","enabled"],
        ["Alarms / Events","open-alarms","enabled"]
      ]},
      {title:"Commissioning and Operations",items:[
        ["Validate Configuration",null,"disabled","Validation command is not connected."],
        ["Build Station Artifact",null,"disabled","Artifact build command is not connected."],
        ["Deploy Station","open-deployment","enabled"],
        ["Users and Roles","open-security","enabled"],
        ["License Manager","open-licensing","enabled"]
      ]}
    ]}
  },
  window: {
    ru:{label:"Окно",groups:[
      {title:"Панели",items:[
        ["Nav","view-nav","enabled"],["Palette","view-palette","enabled"],["Inspector","view-inspector","enabled"],
        ["Console","view-console","enabled"],["Validation","view-validation","enabled"],["Events","view-events","enabled"],["Jobs","view-jobs","enabled"]
      ]},
      {title:"Представления",items:[
        ["Следующее представление","next-view","enabled"],
        ["Предыдущее представление","previous-view","enabled"],
        ["Закрыть текущее представление","close-view","enabled"]
      ]},
      {title:"Расположение",items:[
        ["Сбросить расположение панелей",null,"disabled","Reset layout появится после сохранения пользовательской компоновки."],
        ["Свернуть Nav",null,"disabled","Используйте кнопку сворачивания в заголовке Nav."]
      ]}
    ]},
    en:{label:"Window",groups:[
      {title:"Docks",items:[
        ["Nav","view-nav","enabled"],["Palette","view-palette","enabled"],["Inspector","view-inspector","enabled"],
        ["Console","view-console","enabled"],["Validation","view-validation","enabled"],["Events","view-events","enabled"],["Jobs","view-jobs","enabled"]
      ]},
      {title:"Views",items:[
        ["Next View","next-view","enabled"],
        ["Previous View","previous-view","enabled"],
        ["Close Current View","close-view","enabled"]
      ]},
      {title:"Layout",items:[
        ["Reset Dock Layout",null,"disabled","Reset layout awaits persistent workspace preferences."],
        ["Collapse Nav",null,"disabled","Use the collapse control in the Nav heading."]
      ]}
    ]}
  },
  help: {
    ru:{label:"Справка",groups:[
      {title:"Документация",items:[
        ["Справка Workbench",null,"disabled","Справочная система будет подключена после подготовки документации."],
        ["Справочник типов объектов",null,"disabled","Object Type Reference ещё не опубликован."],
        ["Справочник компонентов",null,"disabled","Component Registry ещё не подключён."],
        ["Сочетания клавиш",null,"disabled","Полная таблица shortcuts появится после фиксации keyboard map."]
      ]},
      {title:"Диагностика",items:[
        ["Анализатор BOX / Сеансы","open-box-analyzer","enabled","Просмотр read-only диагностики BOX session/channel; экспорт только разрешённых записей."],
        ["Состояние подключения","connection-info","enabled"],
        ["Версия Workbench","about-workbench","enabled"]
      ]}
    ]},
    en:{label:"Help",groups:[
      {title:"Documentation",items:[
        ["Workbench Help",null,"disabled","Help system awaits published documentation."],
        ["Object Type Reference",null,"disabled","Object Type Reference is not published."],
        ["Component Reference",null,"disabled","Component Registry is not connected."],
        ["Keyboard Shortcuts",null,"disabled","Full shortcut map is not finalized."]
      ]},
      {title:"Diagnostics",items:[
        ["BOX Analyzer / Sessions","open-box-analyzer","enabled","Read-only BOX session/channel diagnostics; export only authorized records."],
        ["Connection Status","connection-info","enabled"],
        ["Workbench Version","about-workbench","enabled"]
      ]}
    ]}
  }
};

const menubar=document.getElementById("main-menubar");
const status=document.getElementById("status-message");
let activeMenu=null;
const menuLanguage=()=>document.documentElement.lang==="en"?"en":"ru";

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
    case "workspace-modules": document.dispatchEvent(new CustomEvent("avic:open-modules")); break;
    case "open-presentation":
      document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{
        id:"presentation-workspace",label:menuLanguage()==="en"?"Pages":"Страницы",
        title:menuLanguage()==="en"?"Page Editor & End-user Presentation":"Редактор страниц и отображение пользователям",
        subtitle:menuLanguage()==="en"?"Engineering authoring → publish → browser presentation":"Создание инженером → публикация → браузер конечного пользователя",
        category:"AVIC Web Presentation Runtime",kind:"presentation-workspace"
      }}));
      break;
    case "open-fbd":
      document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{
        id:"module-fbd",label:menuLanguage()==="en"?"FBD / Wire Sheet":"FBD / Wire Sheet",
        title:"FBD / Wire Sheet",subtitle:menuLanguage()==="en"?"Station logic editor":"Редактор логики Station",
        category:"FBD / Scheduler",kind:"fbd-editor"
      }}));
      break;
    case "open-search-workspace":
      document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{
        id:"search-workspace",label:menuLanguage()==="en"?"Search":"Поиск",
        title:menuLanguage()==="en"?"Search":"Поиск",
        subtitle:menuLanguage()==="en"?"Project search":"Поиск по Project",
        category:"Search / search-ux",kind:"search-workspace"
      }}));
      break;
    case "open-search": {
      document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{
        id:"search-workspace",label:menuLanguage()==="en"?"Search":"Поиск",
        title:menuLanguage()==="en"?"Search":"Поиск",
        subtitle:menuLanguage()==="en"?"Project search":"Поиск по Project",
        category:"Search / search-ux",kind:"search-workspace"
      }}));
      document.getElementById("quick-search")?.focus();
      menuStatus(menuLanguage()==="ru"?"Рабочая область поиска открыта; Quick Search готов к вводу.":"Search Workspace is open; Quick Search is ready.");
      break;
    }
    case "open-bql": case "open-batch-jobs": case "open-serial-service": case "open-query": case "open-query-table": case "open-smart-table": case "open-system-index": case "open-raster": case "open-program": case "open-graphics": case "open-history": case "open-schedules": case "open-alarms": case "open-network": case "open-security": case "open-licensing": case "open-deployment": {
      const catalog={
        "open-serial-service":["module-serial","Serial Port Service","Serial Port Service","Niagara serial-rt defines the serial service and channel parameters. serial-wb adds FlowControlModeFE, a Workbench property editor for SerialFlowControlMode—not a standalone port manager. AVIC maps this to the Property Sheet; allowed modes must come from Rust Serial Service and selected-adapter capabilities. The Rust Supervisor retains exclusive physical-port lease ownership for BACnet MS/TP and Modbus RTU. The port manager and API are not connected yet.","Niagara serial-rt defines ISerialService and ISerialPort, baud rate, data bits, parity, stop bits, flow control and SerialHelper. In AVIC the Rust Supervisor exclusively grants and revokes physical-port leases; BACnet MS/TP and Modbus RTU share this lifecycle. The port manager and API are not connected yet.","Serial / serial-rt + serial-wb"],
"open-bql":["module-bql","BQL / Query Language","BQL / Query Language","Niagara bql-rt declares BqlEngine on ComponentSpace and HistorySpace, BqlScheme (bql:), local/FOX resolvers, Select/Path/Extent/Top, typed filter agents, result tables, aggregates and DynamicTimeRange. bql-ux adds Boolean/String/Integer/Numeric/BitString/AbsTime/Enum/Facets Filter Editors, FilterEntryEditor, FilterSetEditor and DynamicTimeRangeEditor. AVIC maps these to one type-aware BQL Query Builder compiled into the typed Rust query-rt AST/plan; permissions and data access stay in Rust. No arbitrary SQL, browser filesystem/socket access or user-code execution. The parser, resolver and editor are not connected yet.","Niagara bql-rt defines BqlEngine, the bql: scheme, Select/Path/Extent, typed filters, result table forms, aggregates and dynamic time ranges; bql-ux adds typed filter editors, FilterEntryEditor, FilterSetEditor and DynamicTimeRangeEditor. AVIC maps these to one type-aware BQL Query Builder compiled into the typed Rust query-rt AST/plan; execution and authorization stay in Rust. The parser, resolver and editor are not connected yet.","BQL / bql-rt"],
                "open-query":["module-query","Query / Data Explorer","Query / Data Explorer","Query / Data Explorer использует типизированный контракт Niagara query-rt. В AVIC требуется Rust Query Engine над канонической моделью; экран, сохранённые запросы и API ещё не подключены.","Query / Data Explorer follows the typed Niagara query-rt contract. AVIC requires a Rust Query Engine over the canonical model; the screen, saved queries and API are not connected yet.","Query / Data Explorer"],
        "open-query-table":["module-query-table","Query Table","Query Table","Query Table использует контракт Niagara queryTable-wb: источник, свойства, колонки, конфигурация и просмотр результата, добавление таблицы на страницу и пакетное редактирование. В AVIC рабочая таблица будет читать типизированные запросы через Rust Query Engine; UI и API ещё не подключены.","Query Table follows Niagara queryTable-wb: source, properties, columns, configuration and result viewing, page insertion and batch editing. AVIC will read typed queries through the Rust Query Engine; UI and API are not connected yet.","Query Table / queryTable-wb"],
        "open-smart-table":["module-smart-table","Smart Table Framework","Smart Table Framework","Niagara smartTableHx-wb defines Smart and Collection Table views, HxFieldSheet, typed filters, tabbed views and CSV/PDF export. AVIC maps this to one reusable Table Framework shared by Query, Points, Alarms, History and Navigator. The Rust-backed data provider, permission-checked field editing and export pipeline are not connected yet.","Niagara smartTableHx-wb defines Smart and Collection Table views, HxFieldSheet, typed filters, tabbed views and CSV/PDF export. AVIC maps this to one reusable Table Framework shared by Query, Points, Alarms, History and Navigator. The Rust-backed data provider, permission-checked field editing and export pipeline are not connected yet.","Smart Table / smartTableHx-wb"],
        "open-templates":["module-templates","Templates / Application Templates","Шаблоны","Niagara template-rt defines TemplateService, ApplicationService, TemplateConfig/Values/State/Info, ConfigBinding, PasswordBinding, TemplateChannel/RelationInfo, NTPL file abstractions, MemoryFileSpace/MemoryScheme, InstallApplicationTemplateJob and UpgradeApplicationTemplateJob. template-wb confirms TemplateSideBarNavTree, TemplateManager, TemplateBogEditor, TemplateConfigEditor, TemplateRelationEditor, TemplateIOEditor, TemplatePxEditor, TemplateHistoryDialog, duplicate/options dialogs, TemplateDeployProgressDialog, TagTable/TemplateTagChooser and input/output/tag-group selection dialogs. WbDeployableNtplFile supports deployable .ntpl/.napl files and a file context-menu agent; dependencies include Wire Sheet, PX Editor and Backup. AVIC maps this to one Rust Template Service and integrated HTML5 Template Workbench with library/tree, structure/configuration/relation/I-O editors, FBD/Graphics integration, history, duplication, tags and staged deployment. PasswordBinding resolves only to SecretStore references. TemplateManager and TemplateView agents declare requiredPermissions metadata for read access; installation/mutation still require separate explicit Security Core authorization. AVIC API, package format, installer and full UI are not connected yet.","Niagara template-rt defines TemplateService, ApplicationService, TemplateConfig/Values/State/Info, ConfigBinding, PasswordBinding, TemplateChannel/RelationInfo, NTPL file abstractions, MemoryFileSpace/MemoryScheme and install/upgrade jobs. template-wb confirms TemplateSideBar/NavTree, TemplateManager, BOG/Config/Relation/IO editors, PX editor/view, history, duplicate/options dialogs, deploy progress, TagTable/TemplateTagChooser and input/output/tag-group selection dialogs. Deployable files use .ntpl/.napl and have a file context-menu agent; dependencies include Wire Sheet, PX Editor and Backup. AVIC maps this to one Rust Template Service and integrated HTML5 Template Workbench with library/tree, structure/configuration/relation/I-O editors, FBD/Graphics integration, history, duplication, tags and staged deployment. PasswordBinding resolves only to SecretStore references. TemplateManager and TemplateView declare read permission on their agents; installation/mutation still require separate explicit Security Core authorization. AVIC API, package format, installer and full UI are not connected yet.","Templates / template-rt"],
        "open-tag-dictionary":["module-tag-dictionary","Tag Dictionary / Semantic Model","Словарь тегов","Niagara tagdictionary-rt defines TagDictionaryService, TagDictionary/SmartTagDictionary, scoped tags, conditional tag rules, logical/type/ancestor/relation conditions, typed device/point/network relations including ChildPointRelation, and standard name/type/input/output/station/history tags. tagdictionary-wb confirms the Workbench TagDictionaryManager agent on TagDictionaryService with requiredPermissions=W, plus SelectFromListDialog and SelectTagGroupDialog. AVIC maps this to a Rust Tag Dictionary and an integrated HTML5 manager for dictionary administration and tag/group selection. Writes require explicit Security Core authorization; the Niagara W permission is not a browser privilege. Tags classify objects but do not replace canonical properties or relations. AVIC runtime API and HTML5 manager are not connected yet.","Niagara tagdictionary-rt defines TagDictionaryService, TagDictionary/SmartTagDictionary, scoped tags, conditional tag rules, logical/type/ancestor/relation conditions, typed device/point/network relations and standard name/type/input/output/station/history tags. AVIC maps this to a Rust Tag Dictionary over the canonical engineering model, shared by Navigator, Search, Query, FBD, Graphics, History and Alarms. Tags classify objects but do not replace canonical properties or relations. The runtime API and Workbench editor are not connected yet.","Tag Dictionary / tagdictionary-rt + tagdictionary-wb"],
        "open-system-monitor":["module-system-monitor","System Monitor Service","Монитор системы","Пара systemMonitor-rt + systemMonitor-wb: Runtime собирает метрики CPU, памяти, платформы и сетевого состояния; Workbench интегрирует мониторинг с графиками, историей, авариями, поиском и отчётами. XML systemMonitor-wb не объявляет собственных типов или modulePart, поэтому отдельный редактор Niagara не подтверждён. В AVIC это должна быть встроенная HTML5-страница поверх Rust Station Health API. JVM-specific метрики не копируем; используем доступные показатели ОС, Rust Runtime и C workers. Сборщик, API и экран пока не подключены.","The systemMonitor-rt + systemMonitor-wb pair: Runtime collects CPU, memory, platform and network-health metrics; Workbench integrates monitoring with charts, history, alarms, search and reports. The systemMonitor-wb descriptor declares no own types or modulePart, so it does not prove a dedicated Niagara editor. AVIC maps this to an integrated HTML5 page backed by the Rust Station Health API. JVM-specific counters are not copied; use metrics available from the OS, Rust Runtime and C workers. The collector, API and page are not connected yet.","System Monitor / systemMonitor-rt + systemMonitor-wb"],
        "open-system-db":["module-system-db","System Database","System Database","Niagara systemDb-rt defines SystemDbService, SystemDb, InactiveSystemDb, SystemDbPingMonitor, SystemDbDeleteJob, SystemDbUnresolvedVirtualHandler and the sys: ORD scheme. AVIC maps this to a Rust-owned system database service for station metadata and lifecycle state, separate from the derived System Index and canonical engineering model. Access is mediated by Rust APIs and Security Core; storage, API and management view are not connected yet.","Niagara systemDb-rt defines SystemDbService, SystemDb, InactiveSystemDb, SystemDbPingMonitor, SystemDbDeleteJob, SystemDbUnresolvedVirtualHandler and the sys: ORD scheme. AVIC maps this to a Rust-owned system database service for station metadata and lifecycle state, separate from the derived System Index and canonical engineering model. Access is mediated by Rust APIs and Security Core; storage, API and management view are not connected yet.","System Database / systemDb-rt"],
        "open-batch-jobs":["module-batch-jobs","Batch Jobs / Device Network Jobs","Пакетные задания","Niagara batchJob-rt defines the execution service; batchJob-wb adds BatchJobList, PrototypeJobList, JobStageBuilder, DeviceNetworkJobView, DeviceTree/DeviceList/DeviceJobList, JobStepDetailsView, DeviceStepDetailsView, BatchJobLogFileView, BatchJobStepLogFileView and retention-policy editors. AVIC maps these to one integrated Batch Jobs Workbench: Queue, Prototypes, Stage Builder, Devices, Execution Details, Logs and Retention. The device tree reuses the canonical Navigator model. This is a verified Niagara UI capability map, not an implemented AVIC screen; the HTML5 manager and Rust API are not connected yet.","Niagara batchJob-rt defines BatchJobService, staged network/device jobs, summaries, history, logs and retention policies. batchJob-wb adds the actual Workbench views: BatchJobList, PrototypeJobList, JobStageBuilder, DeviceNetworkJobView, DeviceTree/DeviceList/DeviceJobList, step-detail viewers, job/step log viewers and retention-policy editors. AVIC maps these to one integrated Batch Jobs Workbench sharing the canonical Navigator device tree. This is a verified Niagara UI capability map, not an implemented AVIC screen; the HTML5 manager and Rust API are not connected yet.","Batch Jobs / batchJob-rt + batchJob-wb",
                "open-system-index":["module-system-index","System Index Service","System Index Service","Niagara systemIndex-rt defines SystemIndexService, SystemIndexer, LocalSystemIndexer, SystemIndexJob, SystemIndexSource, SystemIndexDescriptor and IIndexQueryProvider. AVIC maps this to a derived Rust index over the canonical engineering model, shared by Search Service and Query Engine. The index is rebuildable and never an independent source of truth; the Rust indexer and query provider are not connected yet.","Niagara systemIndex-rt defines SystemIndexService, SystemIndexer, LocalSystemIndexer, SystemIndexJob, SystemIndexSource, SystemIndexDescriptor and IIndexQueryProvider. AVIC maps this to a derived Rust index over the canonical engineering model, shared by Search Service and Query Engine. The index is rebuildable and never an independent source of truth; the Rust indexer and query provider are not connected yet.","System Index / systemIndex-rt"],
        "open-raster":["module-raster","Raster Images","Raster Images","Raster Images использует контракт Niagara raster-wb: просмотр PNG/GIF/JPEG/SVG, миниатюры каталогов, сетка изображений и Picture. AVIC должен предоставлять изображения как проверенные assets через Rust Host, без прямого доступа браузера к файловой системе; редактор и asset API ещё не подключены.","Raster Images follows Niagara raster-wb: PNG/GIF/JPEG/SVG viewing, directory thumbnails, picture grids and Picture objects. AVIC must serve validated assets through the Rust Host without browser filesystem access; the editor and asset API are not connected yet.","Raster / Asset Browser"],
        "open-search":["module-search","Search / Поиск","Search","Niagara search-wb связывает поиск с Workbench через FxQuickSearch (агент профиля Workbench) и SearchSideBar. Вместе с search-ux и search-rt это задаёт постоянный Quick Search и общую панель результатов; в AVIC подключён Rust Tree Search API и боковая SearchSideBar с синхронизацией Navigator; межмодульные провайдеры ещё не реализованы.","Niagara search-wb integrates search into Workbench through FxQuickSearch (a WbProfile agent) and SearchSideBar. Together with search-ux and search-rt, this defines persistent Quick Search and a shared results sidebar; AVIC has the Rust Tree Search API and a docked SearchSideBar synchronized with Navigator; cross-module providers remain pending.","Search / search-rt"],
        "open-program":["module-program","Program Editor","Program Editor","Program Editor ожидает HTML5 source editor, Field Sheet, ProgramService API, безопасную компиляцию и подпись артефактов Rust. Выполнение не будет запускаться из браузера.","Program Editor awaits the HTML5 source editor, Field Sheet, ProgramService API, safe compilation and Rust artifact signing. Execution will not be launched by the browser.","Program / ProgramService"],
        "open-fbd":["module-fbd","FBD / Wire Sheet","FBD / Wire Sheet","Редактор ожидает подключения графического canvas и Rust page/command API.","Editor awaits the graphical canvas and Rust page/command API.","FBD / Scheduler"],
        "open-graphics":["module-graphics","Graphics / Mnemoschemes","Graphics / Mnemoschemes","Редактор мнемосхем ожидает SVG canvas, binding inspector и Graphics API.","Graphics editor awaits the SVG canvas, binding inspector and Graphics API.","Graphics / PX"],
        "open-history":["module-history","Trends / Histories","Trends / Histories","Просмотр истории и графиков ожидает History API и поток временных рядов.","History and trend views await the History API and time-series stream.","History / Trends"],
        "open-schedules":["module-schedules","Schedules","Schedules","Редактор календарей и расписаний ожидает Schedule API и модель календаря.","Calendar and schedule editor awaits the Schedule API and calendar model.","Schedules"],
        "open-alarms":["module-alarms","Alarms / Events","Alarms / Events","Консоль аварий ожидает Alarm API, подтверждения и журнал событий.","Alarm console awaits the Alarm API, acknowledgement and event journal.","Alarms / Events"],
        "open-network":["module-network","Networks & Drivers","Networks & Drivers","Менеджер сетей и драйверов должен управлять Rust-owned driver manifests, transport bindings, устройствами и командами конфигурации. Полный редактор пока не подключён.","Network and Driver Manager must manage Rust-owned driver manifests, transport bindings, devices and configuration commands. The full editor is not connected yet.","Network / Driver Manager"],
        "open-security":["module-security","Users / Roles","Users / Roles","Экран пользователей и ролей ожидает интеграции с Security Core, сессиями, RBAC и аудитом. Никаких обходных учётных записей не предусмотрено.","User and Role Manager awaits Security Core, sessions, RBAC and audit integration. No bypass accounts are provided.","Security / Identity"],
        "open-licensing":["module-licensing","Licensing","Licensing","Экран лицензирования должен показывать Host-ID, подпись offline-лицензии, срок действия и лимиты точек. UI ещё не подключён к Licensing API.","License Manager must display Host-ID, offline license signature, expiry and point limits. The UI is not connected to the Licensing API yet.","Licensing"],
        "open-deployment":["module-deployment","Deployment","Deployment","Deployment workspace должен собирать Station Artifact, проверять Generation и управлять доставкой и активацией на PC/JACE-like controller.","Deployment workspace must build Station Artifacts, verify Generation and coordinate delivery and activation on PC/JACE-like controllers.","Deployment"]
      };
      const v=catalog[action];const en=document.documentElement.lang==="en";
      document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{id:v[0],label:en?v[2]:v[1],title:en?v[2]:v[1],subtitle:en?"Integration status":"Состояние интеграции",category:v[5],status:en?"Editor integration pending":"Редактор ожидает интеграции",description:en?v[4]:v[3],kind:"module-status"}}));
      break;
    }
    case "next-view": document.dispatchEvent(new CustomEvent("avic:next-view")); break;
    case "previous-view": document.dispatchEvent(new CustomEvent("avic:previous-view")); break;

    case "project-open": document.getElementById("project-id")?.focus(); menuStatus(menuLanguage()==="ru"?"Введите Project ID и нажмите «Открыть».":"Enter a Project ID and select Open."); break;
    case "project-refresh": click("reload-tree"); break;
    case "search-focus": document.getElementById("quick-search")?.focus(); menuStatus(menuLanguage()==="ru"?"Введите запрос и нажмите Enter.":"Enter a query and press Enter."); break;
    case "next-search-result": document.dispatchEvent(new CustomEvent("avic:search-result-step",{detail:{step:1}})); break;
    case "previous-search-result": document.dispatchEvent(new CustomEvent("avic:search-result-step",{detail:{step:-1}})); break;
    case "clear-search": click("clear-quick-search"); break;
    case "view-nav": document.querySelector('.dock-tab[data-dock="nav"]')?.click(); break;
    case "view-palette": document.querySelector('.dock-tab[data-dock="palette"]')?.click(); break;
    case "view-inspector": document.querySelector(".inspector-dock")?.scrollIntoView({block:"nearest"}); menuStatus(menuLanguage()==="ru"?"Панель Inspector расположена справа.":"Inspector is docked on the right."); break;
    case "view-console": case "view-validation": case "view-events": case "view-jobs":
      document.querySelector('.bottom-tab[data-bottom="'+action.slice(5)+'"]')?.click(); break;
    case "view-property": document.querySelector("#tree-root .tree-row.selected")?.click(); break;
    case "close-view": document.dispatchEvent(new CustomEvent("avic:close-view")); break;
    case "runtime-refresh":
      if(document.getElementById("refresh-runtime")?.disabled){menuStatus(menuLanguage()==="ru"?"Выберите Station для обновления Runtime.":"Select a Station to refresh Runtime.");}
      else click("refresh-runtime");
      break;
    case "discover": {
      const button=document.querySelector("#detail-content .discovery-action");
      if(button)button.click();
      else menuStatus(menuLanguage()==="ru"?"Выберите BACnet или Modbus Driver в дереве.":"Select a BACnet or Modbus Driver in Nav.");
      break;
    }
    case "open-box-analyzer": {
      const en=menuLanguage()==="en";
      document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{
        id:"module-box-analyzer",label:en?"BOX Analyzer / Sessions":"Анализатор BOX / Сеансы",
        title:en?"BOX Analyzer / Session Diagnostics":"Анализатор BOX / Диагностика сеансов",
        subtitle:en?"Read-only BOX transport diagnostics":"Диагностика BOX-транспорта только для чтения",
        category:"BOX / boxAnalyzer-rt + boxAnalyzer-wb",
        status:en?"UI contract confirmed · runtime pending":"Контракт UI подтверждён · Runtime ожидает интеграции",
        description:en?"Niagara boxAnalyzer-rt declares BoxAnalyzer and BoxFrameRecord. boxAnalyzer-wb confirms BoxAnalyzerView on BoxAnalyzer and BoxAnalyzerViewExporter on BoxAnalyzerView. AVIC target: a read-only, session-scoped frame/event table with time ordering, channel/direction filters and authorized export through Rust Host. Exact frame fields, capture/retention controls and export format are not established by this descriptor. AVIC capture/parser/store/API and live diagnostics are not connected yet; secrets and payloads remain redacted by default.":"Niagara boxAnalyzer-rt объявляет BoxAnalyzer и BoxFrameRecord. boxAnalyzer-wb подтверждает BoxAnalyzerView на BoxAnalyzer и BoxAnalyzerViewExporter на BoxAnalyzerView. Цель AVIC: таблица кадров/событий с привязкой к сессии, сортировкой по времени, фильтрами канала/направления и разрешённым экспортом через Rust Host. Точные поля кадра, управление захватом/хранением и формат экспорта этот XML не раскрывает. Захват, parser, store, API и живая диагностика AVIC ещё не подключены; секреты и payload по умолчанию скрыты.",
        kind:"module-status"
      }}));
      break;
    }
    case "connection-info": {
      const value=document.getElementById("connection-state")?.textContent||"—";
      menuStatus((menuLanguage()==="ru"?"Состояние подключения: ":"Connection status: ")+value);
      break;
    }
    case "about-workbench":
      menuStatus(menuLanguage()==="ru"?"AVIC Engineering Workbench · HTML5/JavaScript UI · Rust-owned model и runtime.":"AVIC Engineering Workbench · HTML5/JavaScript UI · Rust-owned model and runtime.");
      break;
  }
}
function renderMenu(button){
  const id=button.dataset.menu;
  const popup=button.parentElement.querySelector(".menu-popup");
  const definition=menuDefinitions[id]?.[menuLanguage()];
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
      if(!enabled)item.title=note||(menuLanguage()==="ru"?"Команда появится после подключения соответствующего редактора или сервиса.":"Available when the corresponding editor or service is connected.");
      if(action)item.dataset.action=action;
      item.addEventListener("click",()=>{
        if(!enabled){menuStatus(note||(menuLanguage()==="ru"?"Команда пока не подключена.":"Command is not connected yet."));return;}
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
  new MutationObserver(()=>closeMenus()).observe(document.documentElement,{attributes:true,attributeFilter:["lang"]});
}
