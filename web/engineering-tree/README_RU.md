# HTML5 Engineering Tree — первый потребитель Rust API

Статус: **SOURCE IMPLEMENTED / BROWSER REGRESSION ADDED / RUST HOST ASSET ROUTES IMPLEMENTED / PRODUCTION AUTH + LAUNCHER PENDING**.

## Назначение

Workbench включает единый обзор модулей AVIC SCADA (`workspace.js`), открываемый через Вид → Все модули AVIC SCADA. Он группирует инженерную основу, редакторы Station и эксплуатационные модули, показывает фактический уровень подключения и ведёт к существующим панелям Nav / Palette. Для отсутствующих редакторов явно отображается состояние интеграции; обзор не подменяет FBD, Graphics, History, Schedule, Alarm, Security, Licensing или Deployment рабочими макетами и не выдаёт их за готовые функции.



Это отдельный HTML/CSS/JavaScript consumer для Rust Engineering API. Он не импортирует Python, не вызывает Python endpoints и не содержит runtime execution logic.

- Конфигурационное дерево читает через `GET /api/v1/projects/{project_id}/tree/children`.
- Live Runtime Overlay читает через `GET /api/v1/projects/{project_id}/applications/{application_id}/stations/{station_id}/runtime/points`.
- Runtime snapshot хранится только в памяти вкладки и никогда не записывается в Project Store.
- UI показывает Quality, Generation и Sequence без подмены отсутствующих значений.
- Дерево использует offset pagination; страницы дочерних узлов загружаются по требованию.
- Поиск использует Rust endpoint `GET /api/v1/projects/{project_id}/tree/search`; breadcrumb запрашивается у `GET /api/v1/projects/{project_id}/tree/breadcrumbs`.
- Driver Property Sheet получает конфигурацию через `GET /api/v1/projects/{project_id}/applications/{application_id}/stations/{station_id}/networks/{network_id}/drivers/{driver_id}`. Отдельное разрешение: `engineering.driver.read`. Ответ включает сохранённые Network kind, Driver, Manifest/protocol, transport binding, Device protocol addresses/verified identity и только те Physical Points, у которых PointOwner точно ссылается на выбранные Network ID + Driver ID. Для каждой точки показываются Device ID, direction, scalar/unit и source binding.
- Для каждого объекта доступны контекстное меню (правый клик и кнопка ⋮), открытие Property Sheet, раскрытие/сворачивание, копирование Node ID и пути. Поддержаны Enter/Space, стрелки и Shift+F10.
- Для Driver добавлена секция Supervisor Runtime: `GET /api/v1/projects/{project_id}/applications/{application_id}/stations/{station_id}/supervisor/workers` получает Station inventory через доверенный `HostControlClient`. API требует `engineering.driver.read`, берёт Installation ID только из зарегистрированной доверенной связи, проверяет Project/Station scope и сверяет Artifact Generation с Runtime Generation. UI показывает только подтверждённые Lifecycle, process state, PID, restart count, last exit, generation и runtime-session attachment; неизвестный Worker и mismatch явно отмечаются, браузер не управляет процессами.
- Nav dock сворачивается в узкую полосу. Нижние Console / Validation / Events / Jobs переключаются; для неподключённых сервисов интерфейс прямо показывает отсутствие API.
- Запросы same-origin используют текущую пользовательскую сессию (`credentials: same-origin`). Секреты, токены и пароли в HTML/JS не хранятся.

## Niagara `bajaScript-ux` → AVIC UX / Script Boundary

Source: supplied Niagara 4.7.110.32 descriptor, module `bajaScript-ux`, runtime profile `ux`, release date 2018-10-09. Description: “Building Automation JavaScript Library”.

### What the descriptor confirms

- Installation flag: `noRunningStation="true"`. This means the module installation does not require a running Station; it does **not** establish that script execution is independent of Station.
- Declared types: `IBajaScriptTypeExt` and `BajaScriptTypeExt`.
- Dependencies include `js-ux`, `web-rt`, `baja`, `control-rt`, `bql-rt`, `history-rt`, `alarm-rt`, `chart-rt`, `entityIo-rt`, `file-rt`, `box-rt`, `query-rt`, `fox-rt`, and platform/network/web components.
- The descriptor declares broad Niagara Java station and Workbench permissions, including file logging, sockets, thread/runtime permissions, environment access and clipboard access. These are not AVIC browser permissions and must not be copied.

### What it does not establish

The XML does not provide method signatures or semantics for either type. It does not identify a script editor, script source format, execution engine, sandbox, binding model, build pipeline, runtime lifecycle, security model or allowed APIs. Dependencies show module integration, not proof that each dependency is directly exposed to scripts.

### AVIC decision

- Keep HTML5/JavaScript as the Workbench presentation/client technology.
- Keep canonical engineering state, automation logic, FBD compilation/scheduling, validation, authorization and execution in Rust-owned services and Station Runtime.
- Do not port Niagara BajaScript or create a second JavaScript automation runtime based only on this descriptor.
- Do not confuse UI JavaScript with user-authored automation scripts.
- If AVIC later requires user-authored scripting, decide its language, sandbox, capabilities, deterministic execution, versioning and audit separately; this descriptor is insufficient evidence for that design.

**Evidence boundary:** two UX type declarations and installation/dependency/permission metadata are confirmed. No AVIC scripting runtime or editor implementation is claimed.
## Niagara `basicDriver-rt` → AVIC Legacy Driver Framework Assessment

Source: supplied Niagara 4.7.110.32 descriptor, runtime profile `rt`, release date 2018-10-09. Its description explicitly says **“Basic Niagara Driver framework (deprecated)”**. Treat this as historical architecture evidence, not as a recommended framework to reproduce.

### Declared types

| Niagara type | What the name establishes | AVIC treatment |
|---|---|---|
| `BasicNetwork` | Generic driver network component | Use canonical Station → Network → Driver hierarchy; no legacy base class |
| `BasicDevice` | Generic device component | Use canonical device model and typed capabilities |
| `CommPlugIn` | Communication plugin abstraction | Protocol-specific C worker configuration through Rust-owned API |
| `BasicProxyExt` | Proxy-point extension | Rust Point/Signal Runtime with typed source, quality and writable capability |
| `BasicPollScheduler`, `IBasicPollable` | Poll scheduler and pollable contract | Rust-owned scheduler and per-protocol polling policies |
| `BasicWorker`, `BasicCoalescingWorker` | Worker abstractions | C worker performs isolated I/O; Rust Supervisor owns process lifecycle |
| `BasicUnsolicitedReceive` | Unsolicited receive abstraction | Protocol-specific inbound event path with bounded queues and validation |
| `BasicPollGroup` | Poll grouping abstraction | Rust scheduling groups with explicit priority, bounds and fairness |
| `SerialNetwork`, `SerialComm` | Serial network/communication components | Shared Rust Serial Service; Supervisor exclusively leases physical ports |

### Dependencies and permission declarations

The module depends on Niagara driver, history, schedule, web, network, control, BQL, chart, alarm, entity I/O, serial, file, query, FOX, platform and baja runtime modules. This indicates integration with those Niagara subsystems; it does not prove that every type uses every dependency.

The descriptor grants broad Niagara Java permissions, including logging file read/write, wide socket accept/connect/listen/resolve, `RuntimePermission setIO`, thread/thread-group modification, shutdown hooks, environment access and Workbench clipboard/window permissions. These belong to Niagara's Java runtime sandbox and must **not** be copied into AVIC.

### AVIC architectural decision

- Do not create an AVIC “Basic Driver” protocol or port the deprecated framework as a common runtime superclass.
- Keep the common driver contract in Rust: canonical network/device/point model, typed capabilities, scheduling, lifecycle, validation and diagnostics.
- Keep protocol I/O in isolated C workers supervised by Rust. A worker must not own canonical model state or persistent history.
- Route serial access through the shared Rust Serial Service and Supervisor-owned exclusive lease; BACnet MS/TP and Modbus RTU must not bypass it.
- Treat unsolicited receive, poll grouping and coalescing as design concepts only. Their actual algorithms, ordering, backpressure, retry and timeout semantics are not specified by this descriptor.
- Do not infer wire formats, protocol support, device discovery behavior or performance guarantees from these type names.

### Evidence boundary

The XML confirms the module is deprecated, its declared type names, dependencies and Niagara permission declarations. It does not reveal method contracts, scheduling algorithms, worker internals, transport framing or UI managers. It does not prove any AVIC implementation. This is a legacy-framework assessment, not an implementation/readiness claim.

## Niagara baja → AVIC Platform Foundation Contract

Source: supplied module descriptor, Niagara Framework 4.7.110.32, runtime profile rt, release date 2018-10-09. It depends on nre-core-* and is a foundational runtime module, not a protocol driver or a dedicated Workbench module.

### Declared framework areas

| Area | Types declared in the XML | AVIC responsibility |
|---|---|---|
| Component model | Component, Station, Folder, AbstractService, ServiceContainer, Action, Topic, Link, Relation | Rust canonical engineering model, Station lifecycle and typed relationships |
| Navigation | NavRoot, NavContainer, NavFileNode, NavFileSpace, INavNode, INavContainer, IIndirectNavNode, RootScheme | One HTML5 Navigator over canonical Project/Station/Network/Driver/Device/Point and scoped file views |
| Views | PxView, AbstractPxView, DynamicPxView, ILoadablePxView | HTML5 workspace/view registry and future graphics/mnemoscheme rendering; exact PX behavior is not disclosed |
| Jobs | JobService, Job, RunnableJob, SimpleJob, JobState, JobLogSequence, StationSaveJob | Rust Job Service with lifecycle, cancellation, bounded execution, logs and audit |
| Files/artifacts | FileSystem, FileSpace, Directory, DataFile, Exporter, IDeployable, ComponentFile, ScopedFileSpace, MemoryFileStore, ZIP types | Rust-owned scoped artifact/file APIs, validated import/export and deployment packages |
| Naming/reference | Ord, OrdScheme, ModuleScheme, ServiceScheme, SlotScheme, ViewScheme, TypeScheme, StationScheme, IP/Local/Root/Query/Spy schemes | Typed Rust object-reference resolver; no unrestricted browser scheme execution |
| Authentication/security | AuthenticationService, Password/SSO/HTTP Basic/Digest/Session ID schemes, credentials, Permissions, PermissionsMap, SecurityService, SecurityInfo | Rust Security Core, authentication/session lifecycle, capability-based authorization and audit |
| Users/roles | UserService, User, UserPrototype, RoleService, Role, AdminRole, AutoLogoffSettings, password strength/history/configuration | HTML5 Users/Roles administration backed by Rust Security Core |
| Typed data/status | Value, Status, StatusBoolean, StatusNumeric, StatusEnum, Facets, Unit, Dimension, TimeZone, AbsTime, RelTime, Date, Time | Rust typed values, quality/status, engineering units, time handling and HTML5 type-aware editors |
| Recovery/platform | IDataRecoveryService, recovery sources, platform interfaces, module/type navigation, module files | Rust recovery/diagnostics and platform-aware deployment |

### Security and file-system boundary

The descriptor lists broad Java permissions for Niagara runtime, Workbench and Station profiles, including file access, sockets, threads, class loading and key-ring/security operations. These are properties of the Niagara Java/NRE sandbox model, not permissions to reproduce in AVIC.

- Rust Host/Supervisor owns process, file and network access; C workers receive only explicitly leased protocol resources.
- HTML5 uses same-origin authenticated Rust APIs; no direct filesystem, arbitrary socket, class-loading or shell access.
- File operations are scoped to project/station/artifact identity, size-limited, validated and audited.
- Passwords and private keys remain in Security Core/SecretStore; no plaintext or reversible password encoder is introduced.
- No permanent developer/master backdoor. User, role and session actions require explicit authorization and audit.
- Recovery is a typed, bounded Rust service with explicit source/target scope and integrity checks.

### Workbench implications

This module supplies concepts used throughout the interface, not a separate Baja window:

- Navigator: component hierarchy, navigation nodes and scoped file navigation.
- Workspace: registered views and object-specific editors.
- Inspector / Property Sheet: typed values, facets, units, status and permissions.
- Jobs dock: shared job state, progress and logs for discovery, import/export, backup and deployment.
- Security administration: users, roles, authentication schemes, sessions and auto-logoff.
- File/artifact workflows: project/station files, templates, backups, exports and deployment artifacts.

### Evidence boundary

The XML confirms type declarations, agent attachments where present, module dependencies and Java permission declarations. It does not provide complete API semantics, field definitions, UI layouts, algorithms or operational guarantees. It does not prove that corresponding AVIC Rust services or HTML5 screens are implemented. This mapping is the target architecture, not a readiness claim.

## Niagara `bajaux-rt` → AVIC Object Reference / View Target Resolution

### Companion web-app descriptor: Workbench Web View servlet

A separate supplied `web-app` descriptor names the display name `bajaux Servlets` and declares:

- Servlet name: `webwidget`.
- Servlet class: `com.tridium.ux.WbWebWidgetServlet`.
- URL mapping: `/webwidget/*`.
- XML comment: “Workbench Web View Servlet”.

This proves the existence of a mapped HTTP servlet entry point for Workbench Web View. It does **not** specify HTTP methods, request/response schemas, authentication/session requirements, returned markup or scripts, widget serialization, error behavior, cache policy, or how the servlet interacts with `WbOrdTargetResolver`. Do not infer those details or equate this servlet with a documented public REST API.

**AVIC mapping:** expose authorized view metadata/resources through the existing same-origin Rust Host and typed route handlers. Resolve object identity and view capability first; apply Security Core authorization and path/scheme allowlists; return only the resources required by that view. No generic URL fetch/proxy, arbitrary file access, raw socket access, or Java servlet compatibility layer. The descriptor is a Niagara reference point, not evidence that an AVIC HTTP route is implemented.



Source: supplied Niagara 4.7.110.32 descriptor, module `bajaux-rt`, runtime profile `rt`, description “Open Web User Interface Architecture”.

### What this exact RT descriptor confirms

- Exactly one declared type: `WbOrdTargetResolver` (`com.tridium.ux.BWbOrdTargetResolver`).
- Runtime dependencies: `web-rt`, `net-rt`, `baja`, `file-rt`.
- A module part named `bajaux-ux` with runtime profile `ux`.
- No widget, view, editor, menu, tree, table or browser component types are declared in this RT descriptor.

The type name supports the conclusion that Niagara has a Workbench ORD target resolution component. The XML does not reveal its method signatures, supported ORD schemes, resolution algorithm, permission checks, URL/route behavior or error semantics. The modulePart indicates a companion UX module, but does not disclose that module's type inventory.

### AVIC mapping

- Implement a Rust-owned typed Object Reference Resolver over canonical engineering object IDs and registered view/resource schemes.
- Resolve only constrained, registered references; reject arbitrary paths, unknown schemes, traversal and unscoped targets.
- Enforce object visibility and action/view authorization through Security Core before returning a target descriptor.
- Return opaque object identity plus an allowed view/route descriptor; HTML5 Workbench performs navigation within the same-origin application.
- Keep browser access away from station filesystems, raw sockets, process controls and internal host paths.
- Connect this resolver to Navigator selection, context menus, bookmarks, search results and workspace tab opening so every module uses one navigation contract.

### Evidence boundary

This descriptor confirms one type and one UX module-part link. It does not specify ORD grammar, supported schemes, resolver behavior, endpoint contracts or the UI manager implementation. The companion `bajaux-ux` descriptor must be examined separately for its own declared types. This is an architecture mapping, not evidence that the AVIC resolver is already implemented.

## Niagara `bajaux-ux` → AVIC Shared Workbench UX Integration

Source: supplied Niagara 4.7.110.32 descriptor, module `bajaux-ux`, runtime profile `ux`, description “Open Web User Interface Architecture”.

### What this exact UX descriptor confirms

- The descriptor declares no own `<types>` and no `<moduleParts>`.
- `<installation noRunningStation="true"/>` means installation does not require a running Station; it does not prove that UX execution is independent of Station.
- Dependencies: `bajaScript-ux`, `history-rt`, `web-rt`, `net-rt`, `baja`, `platform-rt`, `control-rt`, `js-ux`, `bql-rt`, `jetty-rt`, `chart-rt`, `gx-rt`, `bajaux-rt`, `alarm-rt`, `entityIo-rt`, `file-rt`, `box-rt`, `query-rt` and `fox-rt`.
- The dependency graph demonstrates the integration context of the web UX architecture: history, alarms, control, charts/graphics, typed queries, entities, files, network and web transport.
- It does **not** declare a concrete UX manager, editor, widget, screen, route or method contract. Dependencies are not proof that every dependency is surfaced in a particular view.
- The separate companion web-app descriptor declares `WbWebWidgetServlet` at `/webwidget/*`; that mapping is an HTTP entry point, not a documented public REST schema.

### AVIC mapping

- Keep one shared HTML5 Workbench shell: Navigator, central Workspace/tabs, Inspector, Property Sheet, menus, dialogs and common typed controls.
- Each AVIC module registers its permitted view descriptors, editors and contextual actions against the shared Workbench contracts; avoid separate module-specific application shells.
- Resolve object identity and view capability through the Rust-owned typed Object Reference Resolver, then authorize the operation/view through Security Core.
- Serve view resources through constrained same-origin Rust Host routes. Do not create a generic proxy or expose arbitrary filesystem paths, sockets, process controls or internal host paths.
- Rust owns canonical object data, runtime state, permissions and API contracts. HTML/CSS/JavaScript provides presentation and interaction.

### Evidence boundary

The descriptor establishes a broad UX dependency graph and install-time property only. It does not establish the exact Niagara widget protocol, servlet payload, session/authentication behavior, route semantics, UX manager lifecycle or screen layouts. Do not copy Jetty/Servlet or Niagara Java permission grants into AVIC. This is a target integration map, not evidence that AVIC's shared UX adapters or module-specific screens are implemented.

## Niagara `baseRtsp-rt` → AVIC RTSP Media Integration Boundary

Source: supplied Niagara 4.7.110.32 descriptor, module `baseRtsp-rt`, description “Basic Rtsp Support Functions”, runtime profile `rt`.

### What this exact descriptor confirms

- Module description: “Basic Rtsp Support Functions”.
- The only declared dependency is `baja`.
- No own `<types>` or `<moduleParts>` are declared.
- The descriptor contains broad Niagara Java permissions for Workbench and Station, including socket access, file logging and runtime/thread permissions. These are Niagara's declared permissions, not an AVIC security design.

This XML does **not** confirm an RTSP client/player, camera object model, streaming server, recording/archive service, authentication flow, codec list, transport modes, UI widget or endpoint contract. “Basic RTSP Support Functions” is a module description, not a complete feature specification.

### AVIC mapping

- Treat RTSP as an optional media-source integration, separate from BACnet/Modbus protocol drivers and from the canonical point/runtime model.
- Use a dedicated, isolated media adapter/service with explicit RTSP(S) endpoint allowlists, bounded connection/stream counts, timeouts, reconnect policy and resource budgets.
- Keep credentials in SecretStore; redact them from logs and never return them to browser code.
- Prevent SSRF: do not accept arbitrary user-controlled URLs, internal metadata endpoints or unrestricted host/port targets. Enforce destination policy at the Rust Host/media-service boundary.
- Expose only authorized source metadata, health and playback capability through Rust APIs. The HTML5 Workbench may host a video panel and a mnemoscheme camera widget only after a real backend and supported browser playback path exist.
- Recording, playback/archive, codec/transcoding, RTSP-over-TCP/UDP behavior, TLS, authentication and camera discovery require separate requirements and tests. Do not infer them from this descriptor.
- Do not port Niagara Java permissions, Jetty/Servlet assumptions or broad socket access into AVIC.

### Evidence boundary

The descriptor is cataloged as a basic RTSP support module only. AVIC has no RTSP worker, media service, video widget, recording pipeline or camera driver proven by this XML. Catalog presence is not runtime readiness.

## Niagara `bajaui-wb` → AVIC HTML5 Workbench UI Framework

Source: supplied Niagara 4.7.110.32 descriptor, module `bajaui-wb`, description “Niagara User Interface Framework”, runtime profile `wb`, release date 2018-10-09.

### Confirmed component families

| Family | Declared Niagara examples | AVIC Workbench mapping |
|---|---|---|
| Menus and commands | MenuBar, Menu, MenuItem, SubMenuItem, ActionMenuItem, Accelerator | Shared top menu, contextual menus, keyboard command registry |
| Toolbar | ToolBar, AbstractBar, Button, ToggleButton | Main toolbar and contextual action strips |
| Inputs and feedback | CheckBox, RadioButton, DropDown, TextField, Slider, SpinnerButton, ProgressBar, ProgressDialog | Typed Property Sheet editors, filters, operation progress |
| Windows and dialogs | Frame, Window, Dialog, RoundedDialog, OptionDialog, ReplaceDialog | Workspace dialogs and confirmations |
| Layout | BorderPane, CanvasPane, EdgePane, FlowPane, GridPane, SplitPane, TabbedPane, ScrollPane, ResponsivePane, ExpandablePane | Resizable Navigator/workspace/Inspector docks, tabs and responsive panels |
| Trees and tables | Tree, TreePane, TreeTable, Table, BoundTable, TableBinding, PagedTable, PageNavigator | Navigator, device/point tables, batch lists, paged histories |
| Graphics | Shape, Ellipse, Line, Path, Polygon, Rect, Picture | HTML/SVG graphics and engineering page primitives |
| Data binding | Binding, ValueBinding, TableBinding | Explicit typed bindings between Rust API data and HTML view models |
| Engineering utilities | Wizard, Bookmark, QuickSearch, FindPane, TextEditor, ColorCoding, KeyBindings | Guided workflows, favorites, search, find, code/config editors and keyboard map |
| Files and artifacts | FileChooser, DirectoryChooser, FileSpaceList, FilePreview, TreeView, ListView | Scoped Rust artifact browser and import/export dialogs |
| Events | FocusEvent, InputEvent, KeyEvent, MouseEvent, MouseWheelEvent, ScrollEvent, WidgetEvent, WindowEvent | Accessible browser event handling and interaction state |

### Dependencies and implementation boundary

The descriptor depends on `gx-rt`, `net-rt`, `baja`, `entityIo-rt`, `file-rt`, `gx-wb` and `fox-rt`. These establish module integration, not exact screen behavior.

Niagara also declares Swing/JavaFX widget wrappers and broad Workbench Java permissions, including `AllPermission`, clipboard, environment and socket access. These are not a design target for AVIC. The AVIC Workbench is native HTML5/CSS/JavaScript, uses Rust-owned APIs and must not expose arbitrary browser filesystem or socket access.

### AVIC shell design implications

1. One persistent Workbench shell: top menu + toolbar, left Navigator, central tabbed workspace, bottom Inspector/Property Sheet dock.
2. Split panes must be resizable; tabs and dock panels share one workspace manager rather than opening disconnected pages.
3. Menus, toolbar buttons, row context menus and keyboard shortcuts must dispatch through one command registry with permission checks and visible disabled/unavailable states.
4. Tables, trees, dialogs, wizards, progress views, search and bookmarks are reusable shared components, not driver-specific copies.
5. Property editors are typed by Rust schema/capabilities; bindings are explicit and validated.
6. File pickers operate on scoped Rust artifact references, never arbitrary local filesystem paths.
7. Graphics use HTML/SVG; no Java Swing/JavaFX compatibility layer is required.

**Evidence boundary:** the descriptor provides a broad inventory of Niagara UI types. It does not specify exact layouts, interaction semantics, shortcut mappings, accessibility behavior, responsive breakpoints or AVIC implementation readiness. The AVIC catalog card is a contract map, not a claim that every listed control already exists.

## Главная оболочка Workbench

- Главное меню содержит восемь согласованных разделов File / Edit / View / Search / Bookmarks / Tools / Window / Help; RU/EN переключает все восемь пунктов в правильном порядке.
- `Ctrl+K` / `Cmd+K` переводит фокус в глобальный поиск Navigator; `Ctrl+Shift+M` / `Cmd+Shift+M` открывает каталог модулей AVIC SCADA.
- На ширине 621–900 px Inspector скрывается, а Navigator и центральная область сохраняют корректную сетку с разделителем. На мобильной ширине дерево располагается над рабочей областью без лишних пустых колонок.
- Splitter-панели остаются управляемыми мышью и клавиатурой; их ширина/высота задаётся CSS-переменными.

## Запуск / интеграция

Frontend разделён на независимые модули:
- `index.html`
- `tree.css`
- `tree-model.js` — чистые функции модели Navigator: иконки/названия типов, пути узлов и ключи станций.
- `tree-api.js` — same-origin клиент Engineering API; получает project ID и AbortSignal через внедрённые функции.
- `inspector.js` — отдельный Property Inspector renderer; получает DOM host и выбранный объект через параметры.
- `property-sheet.js` — renderer центрального Property Sheet; получает canonical node, runtime cache и callbacks через dependency injection, не владеет API/state.
- `tree-interactions.js` — контекстное меню Navigator и clipboard; выбор узла, раскрытие дерева и статус передаются через callbacks, модуль не владеет моделью.
- `tree-renderer.js` — формирует строки Navigator и обновляет live-значения; state и handlers получает через dependency injection.
- `menus.js` — верхние раскрывающиеся меню, RU/EN подписи и безопасные состояния команд.
- `workspace.js` — единый каталог модулей SCADA с группировкой и фактическими статусами подключения; не содержит фиктивных редакторов.
- `view-manager.js` — многовкладочная центральная рабочая область, переключение и закрытие представлений, автоматическое открытие Property Sheet при выборе узла Navigator, Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+W. Поддерживает отдельный mount lifecycle для реальных редакторов.
- `fbd-editor.js` — HTML5 Wire Sheet: canvas с сеткой, локальные point references из Navigator, перемещение карточек и контекстный Inspector. Это несохранённый черновик вкладки; Component Registry, проверка портов, FBD document persistence и команды компиляции ещё не подключены. Блоки не подделываются и не исполняются в браузере.
- `Program Editor` добавлен в общий каталог и Tools menu по Niagara `program-rt` / `program-wb`: ProgramEditor, FieldSheet, Recompile, RobotEditor, ModuleBuilder, BatchEditor и code signing. Это пока честно обозначенный integration surface; редактор кода, ProgramService, безопасная компиляция и подпись артефактов ещё не подключены.
- `Query / Data Explorer` добавлен в общий каталог по Niagara `query-rt` (Niagara 4.7.110.32). Каталог фиксирует семантический контракт для будущего Rust Query Engine:
  - источники/области выборки: `Extent`, `SingleExtent`, `TypedExtent`;
  - выбор полей: `Projection`, `ProjectionColumn`, `Column`, `ProjCol`;
  - условия: `Predicate`, `Expression`, `BinaryExpression`, `UnaryExpression`, `FieldExpression`, `FunctionExpression`, `ListExpression`, `SimpleExpression`, `Null`;
  - сортировка и группировка: `Ordering`, `OrderByColumn`, `OrderByCol`, `Grouping`, `GroupByColumn`, `Having`;
  - планирование/исполнение: `QueryNode`, `Query`, `ICompiledQuery`, `IQueryFilter`, `QueryEngine`.
  - В AVIC это не перенос Java/Baja-классов: Rust задаёт типизированный AST, проверку полей/типов и операторов, компиляцию в безопасный план чтения канонической модели и единые фильтры. Никакого произвольного SQL или доступа к файловой системе из UI.
  - Планируемые потребители: Navigator search, таблицы Points/Devices, History/Trends, Alarms/Events и отчётные выборки. Один query contract должен переиспользоваться этими модулями.
  - **Статус:** capability зарегистрирована в Workbench module catalog; Rust Query Engine, API endpoint, сохранённые запросы и Data Explorer UI ещё не реализованы/не подтверждены. Не считать функцию готовой.
- `BQL / Query Language` добавлен отдельным слоем по Niagara `bql-rt` (Niagara 4.7.110.32), не смешивая язык запросов с типизированной моделью `query-rt` и UI-таблицей `queryTable-wb`:
  - язык/выполнение: `BqlEngine`, `BqlScheme` (`bql:`), `BqlExprFactory`, `BqlLibrary`, `Select`, `Path`, `Extent`, `Top`;
  - разрешение источников: `IBqlResolver`, `LocalBqlResolver` на `LocalHost`, `FoxBqlResolver` на `FoxSession`; движок объявлен для `ComponentSpace` и `HistorySpace`;
  - фильтры: `FilterSet`, `FilterEntry`, `RangeFilter`, `NullFilter` и типизированные фильтры Boolean, numeric, Enum, String/Ord, AbsTime, BitString, Facets;
  - результаты: `ProjectionTable`, `ObjectTable`, `DistinctTable`, `AggregateTable`, `TopTable`, `ObjectList`, `BogCollection`;
  - агрегаты и время: `Avg`, `Count`, `Max`, `Min`, `Sum`, `DynamicTimeRange`, `DynamicTimeRangeType`;
  - AVIC архитектура: BQL-подобный ограниченный язык компилируется в AST/план Rust Query Engine по контракту `query-rt`. Query Table и Smart Table отображают результаты, Search/History/Alarms/Points используют общие типизированные провайдеры. Не выполнять произвольный SQL, выражения как пользовательский код или прямой доступ браузера к файлам/сокетам; resolver и авторизация остаются в Rust.
  - `bql-ux` подтверждает UI-редакторы `BooleanFilterEditor`, `StringFilterEditor`, `IntegerFilterEditor`, `NumericFilterEditor` (Float/Double), `BitStringFilterEditor`, `AbsTimeFilterEditor`, `EnumFilterEditor`, `FacetsFilterEditor`, `FilterEntryEditor`, `FilterSetEditor`, `DynamicTimeRangeEditor`. В AVIC это единый BQL Query Builder: тип выбранного поля определяет конкретный редактор условия; несколько условий собираются в Filter Set, а динамический временной диапазон задаётся отдельным контролом. Это UX-контракт, не доказательство наличия готового редактора/парсера.
  - **Статус:** каталог и Tools entry фиксируют Niagara capability contract. BQL parser/compiler, resolver/provider registry, saved queries и Data Explorer UI ещё не реализованы/не подтверждены.
- `tree.js` — Navigator state, tree interactions, selection и асинхронные операции; передаёт отображение Property Sheet отдельному модулю.
- `shell.js` — Workbench shell language preferences and resizable dock layout.

Rust Engineering Host включает их в бинарную сборку через `include_str!` и монтирует маршруты `/`, `/tree.css`, `/tree.js`, `/shell.js`, `/workspace.js`, `/view-manager.js`, `/tree-model.js`, `/tree-api.js`, `/inspector.js`, `/tree-renderer.js`, `/menus.js`, `/property-sheet.js`, `/tree-interactions.js`, `/fbd-editor.js`. Эти маршруты проходят через общий Host authentication middleware и audit chain вместе с Engineering API. Ответы задают MIME-типы, CSP, `no-cache` и `nosniff`. Браузер обращается к API same-origin; CORS не открывается.

Ограничение: `EngineeringHost::serve()` уже реализован как библиотечный метод, но отдельный production executable/launcher и конкретная реализация `EngineeringAuthenticator`, связанная с Security Core session/token validation, ещё не подтверждены. Поэтому пока нельзя объявлять Workbench доступным как готовую службу.

Открытие после запуска доверенного Rust Host: `/`, затем ввести Project ID в форме.

## Асинхронная модель представления

- При смене Project или режима поиска предыдущие запросы представления отменяются через `AbortController`.
- Каждый view имеет монотонный `viewEpoch`; ответы предыдущего epoch не имеют права изменять дерево, Property Sheet или Runtime Overlay.
- Breadcrumb привязан к конкретному Project и текущему selection epoch.
- Lazy expansion сериализована по Node ID в пределах текущего view, чтобы быстрые повторные нажатия не создавали дублирующие запросы и узлы.
- `AbortError` при штатном переключении представления не отображается как отказ Rust API.
- Эти проверки защищают браузерный клиент от гонок, но не заменяют серверную авторизацию, revision/CAS или Generation fencing.

## Асинхронная модель представления

- При смене Project или режима поиска предыдущие запросы представления отменяются через `AbortController`.
- Каждый view имеет монотонный `viewEpoch`; ответы предыдущего epoch не имеют права изменять дерево, Property Sheet или Runtime Overlay.
- Breadcrumb привязан к конкретному Project и текущему selection epoch.
- Lazy expansion сериализована по Node ID в пределах текущего view, чтобы быстрые повторные нажатия не создавали дублирующие запросы и узлы.
- `AbortError` при штатном переключении представления не отображается как отказ Rust API.
- Chromium regression test использует контролируемый mock API: старый Project и старый search result возвращаются с задержкой; проверяются защита от устаревших ответов и отсутствие дублирующих запросов при двойном раскрытии узла. Это проверка поведения браузерного клиента, а не интеграционная проверка Rust API/auth.
- Эти проверки не заменяют серверную авторизацию, revision/CAS или Generation fencing.

## Ограничения

- Это read-only Engineering Tree + live snapshot consumer, не полноценная Niagara-подобная инженерная станция.
- Есть Chromium browser regression на mock API, включая защиту от гонок, RU/EN и изменение размеров панелей. Rust Host asset routes и общий auth/audit middleware реализованы и покрыты unit tests; production launcher и конкретная Security Core authenticator интеграция ещё не подтверждены.
- Нет WebSocket/SSE подписки; обновление Runtime выполняется вручную.
- API v1 ограничивает один Runtime snapshot размером до 4096 точек; paging Runtime snapshot ещё не реализован.
- Нет команд записи в Station и сохранения FBD-графа; FBD UI пока хранит только локальные point references текущей вкладки. Discovery, полная настройка драйверов, alarms/history. Контекстное меню намеренно не показывает New/Edit/Delete/Copy/Paste, пока Rust command API не реализует и не авторизует эти операции.
- Текущий Rust Tree DTO даёт конфигурационную топологию Network/Driver/Device/Point. Отдельный Driver Interface API раскрывает сохранённые Driver Manifest, protocol, transport binding, Device identity и привязанные Physical Points (с фильтрацией по точной паре Network/Driver). Supervisor inventory проходит через отдельный межпроцессный Host Control v1: Linux Engineering Host использует UDS-клиент с проверкой socket owner и `SO_PEERCRED`; Windows использует Named Pipe-клиент с проверкой SID процесса-сервера. Оба транспорта имеют ограничение размера кадра и deadline. Реестр API принимает `HostControlRequestClient`, а `EngineeringHost` предоставляет `register_supervisor_uds_station` / `register_supervisor_named_pipe_station` для доверенного lifecycle/deployment owner после подтверждённой активации Station. HTTP endpoint остаётся read-only и требует Project/Station + Installation grants и `engineering.driver.read`. UI показывает фактические lifecycle/process/PID/generation/restart/last-exit/registry/critical/runtime-session поля. Lease и watchdog telemetry как отдельные значения в inventory ещё не публикуются.
- В текущей модели путь драйвера — `Station → Networks → Network → Driver → Device → Point`. Сами BACnet/IP, BACnet MS/TP, Modbus TCP и Modbus RTU отображаются через сохранённые canonical Network/Driver/Device объекты. Неподтверждённые устройства и discovery observations не превращаются в рабочие Device/Point.
- Static assets включены в crate Rust Engineering Host; пока не подтверждён запуск отдельного production executable с реальной Security Core authenticator.
- Не считать PR принятым или готовым к эксплуатации до Linux/Windows Rust CI, browser tests и host integration.

## Приёмка следующего этапа

1. Создать production launcher для Engineering Host с безопасной конфигурацией адреса, store path и shutdown.
2. Подключить реальную Security Core session/token validation к `EngineeringAuthenticator`; проверить scopes и Project grants (`engineering.tree.read`, `engineering.runtime.read`).
3. Browser E2E: загрузка Project → раскрытие Application/Station/Network/Driver/Device/Points; проверка Driver Interface manifest/transport/device/physical-point bindings → Runtime snapshot.
4. Проверить пустое значение, Good/Uncertain/Bad/CommLost, недоступный Runtime, Generation replacement и config revision conflict.
5. Проверить >100 дочерних узлов и все страницы; >4096 точек должно давать явную ошибку API, а не частичный «успешный» snapshot.
6. Только после этого подключать непрерывные обновления и дальнейшие инженерные функции.


## Визуальная модель Workbench

Обновлённая оболочка следует инженерной компоновке Niagara Workbench:
- верхняя строка меню и toolbar с navigation path / breadcrumb;
- левый dock с переключением Nav и Palette;
- центральная вкладка Property Sheet как рабочая область;
- отдельный Inspector справа;
- нижний dock для Console / Validation / Events / Jobs;
- компактные строки дерева, disclosure controls, выбранный узел выделяется нейтральным серым;
- значения Runtime не смешиваются с конфигурационными свойствами.

Это **Niagara-inspired layout**, а не копия закрытых/непубличных исходников Tridium и не заявление о полном совпадении с Niagara 5. Публичная страница Tridium для Niagara 5 указывает на обновления Workbench UI/UX и Dark Mode, но не раскрывает полный визуальный спецификатор или все элементы интерфейса. Поэтому компоновка Nav / Palette / Property Sheet / Wire Sheet опирается на документированные Workbench workflows и официальные учебные материалы Niagara, а Niagara 5 остаётся целевым современным ориентиром.

Неактивные будущие представления и команды нельзя выдавать за реализованные. В этой версии функциональны Nav tree, Rust search, breadcrumb, контекстные действия чтения/копирования, Palette/Nav dock switch, Property Sheet, Inspector, сворачивание Nav и ручной Runtime refresh. Validation/Events/Jobs имеют явные состояния отсутствующего API; они не выдают заглушки за реальные журналы или задачи. FBD Wire Sheet уже имеет HTML5 canvas и подключение выбора Point из Navigator, но не имеет persistence/compile API. FBD Wire Sheet уже имеет HTML5 canvas и подключение выбора Point из Navigator, но не имеет persistence/compile API. Остальные инженерные редакторы подключаются только после реализации соответствующих Rust API и UI workflows.


## Оболочка Workbench: RU/EN и панели

- Переключатель RU / EN находится в верхней строке; выбор сохраняется в настройке браузера.
- Левое дерево и правый Inspector изменяют ширину перетаскиванием вертикальных разделителей. Для разделителей доступны клавиши стрелок; Shift увеличивает шаг изменения.
- Нижний dock изменяет высоту перетаскиванием горизонтального разделителя.
- Размеры ограничены минимальными и максимальными значениями, чтобы рабочая область не исчезала.
- На узких экранах разделители скрываются, а компоновка переключается в компактный режим.
- Это оболочечные функции. Они не означают, что ещё не подключённые редакторы, Runtime API или сервисы уже реализованы.

## Niagara `tagdictionary-rt` → AVIC Tag Dictionary / Semantic Model

The runtime descriptor defines `TagDictionaryService`, `TagDictionary`, `SmartTagDictionary`, tag and scoped-tag rules, rule scopes/conditions, tag groups and data policies. Its condition vocabulary includes logical `Always/Never/And/Or`, boolean filters, type checks, ancestor checks and relation checks. Its relation vocabulary includes parent/child device, point, component and network relations. Standard tags cover names/display names, types, input/output roles, station identity and history identifiers/markers. The descriptor also declares tag-group monitoring and info-list/group metadata types.

AVIC maps this to a Rust Tag Dictionary over the canonical engineering model. Tags provide semantic classification and discoverability across Navigator, Search, Query, FBD, Graphics/mnemoschemes, Schedules, History and Alarms. Typed relations represent structural facts such as device→point, network→device and component parent/child; they must be validated against canonical object identity and ownership. Rule evaluation must be deterministic, bounded and type-safe, with explicit scope, provenance and conflict handling. Tag groups and data policies can drive reusable filters, table columns, templates and monitor groupings. Tags must not duplicate or override canonical engineering properties, protocol addresses, runtime values or authoritative object relations. The browser consumes permission-checked Rust APIs; it receives no Niagara-style station filesystem/socket/process permissions. Current catalog/menu entries record the contract only: Rust dictionary storage/API, rule evaluator, relation adapters and Workbench tag editor are not yet connected.

## Niagara `template-rt` → AVIC Template Service / Application Templates

The runtime descriptor defines `TemplateService`, `ApplicationService`, `TemplateInfo`, `TemplateConfig`, `TemplateValues`, `TemplateState`, `TemplateChannel`, `RelationInfo`, `ConfigBinding` and `PasswordBinding`. It also declares `INtplFile`/`NtplFile`, `MemoryFileSpace`/`MemoryScheme`, `InstallApplicationTemplateJob` and `UpgradeTemplateJob`. Dependencies on `tagdictionary-rt`, converters, query and search indicate that templates interact with semantic metadata, conversion, querying and discovery. The descriptor confirms Runtime types and a `template-wb` module part, but does not reveal the Workbench UI types or detailed package schema; those must be confirmed by the corresponding WB descriptor.

AVIC maps this to one Rust-owned Template Service integrated into the shared HTML5 Workbench. Templates should package reusable engineering structures: station/application configuration, devices and points, FBD logic, graphics/mnemoschemes, bindings, schedules and tag metadata, subject to supported artifact boundaries. User-created AHU and equipment templates must be versioned, clonable and composable without rewriting existing modules. The lifecycle needs inspect/preview, schema and AVIC-version compatibility checks, dependency resolution, permission checks, staged install, validation, atomic activation/rollback, upgrade planning and job progress/cancellation. A template must never silently overwrite live station objects or physical device configuration.

`PasswordBinding` is security-sensitive: templates may contain a typed secret slot or SecretStore reference, never plaintext credentials or exported secret material. Installation binds the slot to an authorized secret through Security Core and the Rust SecretStore; logs and previews redact secret values. `MemoryScheme` is treated as an internal template resource abstraction, not permission for browser code to access arbitrary files. The AVIC Template Service, package format, installer/upgrader and HTML5 manager are not yet implemented; this XML establishes the Runtime capability contract only.

## Niagara `template-wb` → AVIC HTML5 Template Workbench

The Workbench descriptor confirms a substantial editor surface. Navigation and management: `TemplateSideBar`, `TemplateSideBarNavTree`, `TemplateManager`, `TemplateView`. Engineering editors: `TemplateBogEditor`, `TemplateConfigEditor`/`TemplateConfigFE`, `TemplateRelationEditor`, `TemplateIOEditor`, `TemplatePxEditor` and `TemplateNewPxViewDialog`. Workflow/support UI: `TemplateHistoryDialog`, `DuplicateTemplateInfo`, `TemplateOptions`, `TemplateDeployProgressDialog`, `SelectFromListDialog`, `SelectInputDialog`, `SelectOutputDialog`, `SelectTagGroupDialog`, `TagTable` and `TemplateTagChooser`. `WbDeployableNtplFile` declares `.ntpl` and `.napl` extensions; `NtplFileMenuAgent` attaches menu behavior to these files. `TemplateComponentMenuDecorator` decorates the Workbench component context menu. Dependencies explicitly include `wiresheet-wb`, `pxEditor-wb`, `backup-rt` and `backup-wb`, alongside template runtime, tags, graphics, charts, history, query and search.

The descriptor marks `TemplateManager` as an agent on `template:TemplateService` with `requiredPermissions="r"`, and `TemplateView` as an agent on `template:NtplFile` with `requiredPermissions="r"`. These are read permissions for those declared agents; they do not establish write authorization for installation, upgrades or editing. AVIC must enforce each mutating command separately through Security Core, with role checks, validation and audit.

AVIC maps `template-rt` + `template-wb` to one integrated HTML5 Template Workbench in the shared shell: a dockable library/sidebar and navigation tree; template file preview and context actions; BOG structure, config, relation and I/O editors; PX/mnemoscheme and FBD/Wire Sheet integration; tag table and tag chooser; history, duplicate and options workflows; and an installation job/progress view. Reusable input/output and tag-group selectors should also be available to Inspector/Property Sheet and other editors. This is not a separate application: it shares the AVIC Navigator, workspace tabs, Inspector, Security Core, Rust Template Service and Station Artifact model.

The AVIC lifecycle must support create/capture, inspect, duplicate, version/history, compatibility and dependency checks, preview/diff, staged install, validation, atomic activation/rollback, upgrade planning and cancellable progress jobs. Never overwrite live station objects or physical device configuration silently. `.ntpl`/`.napl` import/export compatibility requires an explicit, validated format adapter; do not assume Niagara binary formats are directly compatible. `PasswordBinding` stores only a typed secret slot or SecretStore reference, never plaintext credentials. The HTML5 browser receives no arbitrary filesystem access; Rust Host owns package storage and import/export. Current AVIC Templates catalog/menu entries describe this target only: the service, format adapter, editors and deployment workflow are not implemented.

## Niagara `tagdictionary-wb` → AVIC Tag Dictionary Workbench Manager

The Workbench descriptor confirms three UI types: `TagDictionaryManager`, `SelectFromListDialog` and `SelectTagGroupDialog`. `TagDictionaryManager` is declared as an agent on `tagdictionary:TagDictionaryService` with `requiredPermissions="W"`; this is direct evidence of a write-capable Workbench manager, not merely a dependency on the runtime module. The two dialogs confirm dedicated selection flows for values and tag groups. The descriptor does not expose their complete layouts or interaction details, so those must not be invented from type names alone.

AVIC treats `tagdictionary-rt` + `tagdictionary-wb` as one capability in the shared HTML5 Workbench. The target manager administers dictionaries and rules; selection dialogs are reusable from Inspector/Property Sheet, object editors, filters and engineering workflows. All mutations go through Rust Tag Dictionary commands and Security Core authorization. Niagara's `W` permission maps to an explicit AVIC write capability and audit trail; it does not grant browser filesystem, socket or process privileges. The AVIC HTML5 manager, selection dialogs, Rust API and write enforcement are not yet implemented; the XML confirms the Niagara feature contract only.

## Niagara `systemMonitor-wb` → AVIC System Monitor Workbench Integration

The Workbench-profile descriptor contains no declared types and no `modulePart`. Therefore it does not, by itself, prove a dedicated Niagara monitor editor or a named view. Its dependency set is the evidence for integration scope: `systemMonitor-rt` supplies the monitor service; `chart-rt` and `history-rt` support metric visualization and history; `alarm-rt` supports alarm workflows; `platform-wb` and `workbench-wb` connect platform/Workbench surfaces; `query-rt`, `search-rt`, `bql-rt` and `neql-rt` provide data selection and discovery; `pdf-wb` indicates a report/export integration dependency.

AVIC treats `systemMonitor-rt` + `systemMonitor-wb` as one product capability: a System Monitor workspace embedded in the shared HTML5 Workbench, not a separate application. Its intended sections are station/platform health overview, live CPU/memory/storage/runtime/worker/network metrics, metric charts, history, alarm thresholds/events, monitor configuration and controlled report export. Data is obtained through Rust Station Health, History, Alarm and Query APIs with Security Core permissions. The descriptor has no own editor types, so the exact Niagara view implementation must not be inferred from dependency names alone. AVIC's page and service are not yet implemented; catalog/menu entries describe the target integration only.

## Niagara `systemMonitor-rt` → AVIC System Monitor Service

The runtime descriptor defines `SystemMonitorService`, `SysMonWorker`, abstract monitor/alarm bases, CPU monitors (`IdleCPUMonitor`, `UsedCPUMonitor`), memory monitors (heap, system, metaspace, code cache and loaded classes), RAM-disk, platform and socket-state monitors, plus `SystemRebootTimeTrigger`. Its dependencies on history, alarm, chart, query, platform and control services indicate an operational monitoring subsystem whose metrics can feed trends and alarm workflows.

AVIC maps this to a Rust-owned Station Health Monitor shared by desktop Station Runtime and embedded/controller deployments. The common metric model should expose CPU utilization/load, memory and process/runtime memory where available, storage/RAM-disk capacity, platform/uptime/reboot information, worker/service health, and network/socket health with explicit platform capability metadata. Niagara JVM-specific measurements (metaspace, code cache, loaded Java classes) must not be copied as if they existed in Rust/C; expose equivalent runtime counters only when the target runtime can measure them. Monitors need bounded sampling, timestamps, units, health state, configurable thresholds, hysteresis/rate limiting and lifecycle-safe cancellation. Alarm and history publication must use shared AVIC services and Security Core; browser code must not receive Niagara station filesystem, environment, socket or process permissions. The current catalog/menu entry records the contract only: no Rust collector, metric API, threshold engine or alarm/history adapter is yet connected.

## Niagara `boxAnalyzer-rt` → AVIC Session / Channel Diagnostics

The descriptor depends on `box-rt` and declares only two runtime types: `BoxAnalyzer` (`BBoxAnalyzer`) and `BoxFrameRecord` (`BBoxFrameRecord`). It also declares a companion `boxAnalyzer-wb` module part, but this descriptor does not include that Workbench module's own type inventory or view/editor declarations. Therefore it confirms an analyzer capability and frame-record model, but not the exact Niagara UI, available counters, filters, retention, export or capture controls.

AVIC mapping:
- Attach BOX analysis to the **Session / Connection Diagnostics** area of the existing Workbench, not to BACnet/Modbus driver configuration and not as a separate protocol.
- Model diagnostic records around bounded, timestamped BOX frame/event metadata: session identity (opaque), channel/type, direction, frame length, timing, outcome and correlation/sequence fields only where the transport actually supplies them. Do not assume the XML proves these exact fields; this is the AVIC target schema to validate against further evidence.
- Provide session-scoped capture windows, bounded retention, filters and export through authorized Rust Host services. Redact credentials, tokens, payload secrets and personal data; default to metadata-only diagnostics. Payload capture, if ever supported, requires explicit elevated permission, narrow time limits and audit.
- Correlate diagnostics with the BOX session/channel lifecycle from `box-rt`, and expose transport errors/latency without turning the analyzer into a command path. Analyzer is read-only and must never send frames or bypass typed channel APIs.
- Keep capture and parsing on the Rust server side. The browser receives sanitized, paginated diagnostic records via same-origin APIs; it gains no raw socket, process, environment or station filesystem access.

**Status:** the companion Workbench descriptor has now been inspected: it confirms `BoxAnalyzerView` and `BoxAnalyzerViewExporter`. This confirms the Niagara UI entry point, but not AVIC implementation or the exact diagnostic record schema.

## Niagara `boxAnalyzer-wb` → AVIC BOX Analyzer Workbench View

The Workbench descriptor confirms two concrete UI types:
- `BoxAnalyzerView` is an agent on `boxAnalyzer:BoxAnalyzer`: the analyzer is opened as a dedicated view bound to the runtime analyzer object.
- `BoxAnalyzerViewExporter` is an agent on `boxAnalyzer:BoxAnalyzerView`: the view has an associated exporter agent.

This establishes a dedicated analyzer view and an export integration point. It does **not** disclose the view's internal columns, exact `BoxFrameRecord` fields, capture start/stop controls, filtering options, retention policy, export formats or whether payload bytes are shown. Dependencies on `box-rt`, FOX, history, BQL/query, chart/GX, PDF, Workbench/Bajaux and command shell show the surrounding integration surface; they do not prove every dependency appears as a control inside this view.

AVIC Workbench mapping:
- Add **BOX Analyzer / Sessions** to Help → Diagnostics and the module catalog, reusing the existing Workbench shell rather than creating a separate application.
- The target view is a read-only, session-scoped diagnostic table/timeline. Candidate filters include session, channel, direction, result and time range, but they must be enabled only when the Rust diagnostic API supplies those fields.
- Export is a view-level action, matching the Niagara exporter agent. AVIC must export only the currently authorized, filtered diagnostic representation through Rust Host; no arbitrary station file paths or direct browser downloads from station storage.
- Keep frame capture, decoding, storage, redaction and authorization server-side. Default to metadata-only records; never expose credentials, tokens or sensitive payloads. Any future payload capture requires explicit elevated permission, bounded capture duration/size and audit.
- Reuse shared Query/Smart Table, History/Chart and PDF/export infrastructure where supported; do not build a second table or export engine.

**AVIC status:** the module catalog and Diagnostics menu now identify this capability and explain the intended view. The actual BOX capture/parser, Rust diagnostic persistence/API, filters, timeline and exporter are not implemented by these metadata changes. UI contract mapping is not runtime readiness.

## Niagara `box-rt` → AVIC Session Transport / Host Gateway

The descriptor describes Niagara's BOX communication/session layer, not a building automation field protocol and not a user-facing Workbench editor. Its declared types include `BoxService`, WebSocket and FOX acceptors/channels, `BoxServlet`, `BoxChannel`, `RegistryChannel`, `ServerSession`, `OrdChannel`, `SysChannel`, `TimeZoneChannel`, `TransferChannel`, `UnitChannel`, `HistoryChannel`, `AlarmChannel`, component-space and Navigator-node session handlers, `BoxQueryResult`/`BoxTable`, `BoxFile`, `BajaScriptClientEnv` and server-side call handling. The descriptor also declares authenticated-user access and broad station-side file/socket permissions; these are Niagara runtime privileges and must not be copied into browser code.

AVIC mapping:
- Treat BOX as a reference for a **server-owned session and channel gateway** connecting the HTML5 Workbench to Rust Engineering Host / Station Runtime APIs. It is not a new Tools menu item or a protocol driver.
- Separate authenticated session establishment/expiry, request dispatch, typed channel capabilities, streaming notifications, file transfer and query/table responses. Candidate channel domains map to AVIC's existing Navigator/Tree, System/Units, Time Zone, Transfer/Assets, History, Alarms and Query services.
- Keep FOX/WebSocket transport details behind the Rust Host. The browser uses same-origin authenticated APIs and narrowly scoped event streams; no arbitrary socket connections, station filesystem access, process/environment access or client-side trust in channel names.
- Every channel operation must be bound to the authenticated principal, session expiry, Project/Station scope, RBAC capability, request limits/deadlines and audit policy. File transfer uses explicit asset/deployment APIs with size/type validation; it must never become a generic station filesystem browser. Server-side calls are allowlisted typed commands, not arbitrary method invocation.
- Do not reproduce Niagara's broad `<<ALL FILES>>` or wildcard socket permissions. AVIC keeps Rust Supervisor/Host as the sole authority for process, file and network access.

**Status:** this XML establishes Niagara's session/channel capability inventory only. AVIC's same-origin Rust Host routes and existing authentication boundary are not proof of a complete session manager, channel registry, WebSocket event transport, transfer service or end-to-end RBAC session lifecycle. Those integrations remain to be implemented and tested.

## Niagara `systemDb-rt` → AVIC System Database Service

The descriptor declares `SystemDbService`, `SystemDb`, `InactiveSystemDb`, `SystemDbPingMonitor`, `SystemDbDeleteJob`, `SystemDbUnresolvedVirtualHandler` and `SystemDbScheme` with ORD scheme `sys:`. Its dependencies span drivers, history, schedules, network, Niagara Virtual, control, BQL/NEQL, charts, graphics, alarms, entity I/O, files, typed Query and FOX. This places the System Database in the station-wide service layer. The module explicitly declares station permissions `NIAGARA_SYSTEM_INDEX` and `SYSTEM_DB_MODIFY`; these are server-side capabilities, not browser privileges.

AVIC maps this to a Rust-owned System Database Service with explicit active/inactive lifecycle, health/ping status, typed system-record access, controlled deletion jobs and unresolved virtual-reference handling. The `sys:` scheme becomes a typed Rust resource namespace with validated identifiers and authorization, not an arbitrary database path exposed to JavaScript. Deletion and other mutations require explicit Security Core authorization, validation, audit and recoverable job semantics.

Keep three layers distinct: (1) the canonical engineering model is the source of truth for station configuration; (2) the System Database stores the defined system/service records and lifecycle state; (3) the System Index is a derived, rebuildable index consumed by Search and Query. Do not let the System Database or its index become a competing copy of canonical engineering objects. `systemIndex-rt` and `systemDb-rt` are related but separate services; the latter is not merely another name for the indexer. The AVIC storage engine, Rust API, `sys:` resolver, ping monitor, deletion job and virtual-reference adapter are not yet implemented.

## Niagara `systemIndex-rt` → AVIC System Index Service

The runtime descriptor defines `SystemIndexService`, `SystemIndexer`, `LocalSystemIndexer`, `SystemIndexJob`, `SystemIndexSource`, `SystemIndexDescriptor` and `IIndexQueryProvider`. Its declared dependencies span drivers, history, schedules, alarms, control, system database, typed query, BQL/NEQL and platform/runtime services. This indicates a station-wide index/query infrastructure, not merely a Navigator tree search.

AVIC maps this to a Rust-owned System Index Service over the canonical engineering model. Indexable domains include projects/stations, networks/drivers/devices/points, object properties and relations, FBD components/connections, graphics/mnemoscheme assets and bindings, schedules, alarms/events, history metadata and engineering resource metadata. The index is derived, rebuildable and versioned against canonical-model revisions; it must never become a second source of truth. Search Service and Query Engine consume typed index-query providers with Security Core enforcing scope and read permissions. Index jobs need bounded work, cancellation, progress, incremental updates and full rebuild/recovery behavior. Niagara's protected station filesystem and System DB permissions are not browser permissions and are not copied into the HTML UI. The current AVIC catalog/menu entry documents the integration contract only; the Rust indexer, durable index storage and cross-domain query provider are not yet implemented.

## Niagara `smartTableHx-wb` → AVIC Smart Table Framework

The module descriptor defines reusable Smart/Collection Table views, `HxFieldSheet`, typed filter editors (string, Boolean, integer, absolute time and enum), tabbed views, and CSV/PDF export types (`SmartTableToCsv`, `SmartTableToPdf`). It also supplies reusable field editors for facets, component names, assignments, days-of-week bits, trigger modes, schedule status, fonts, colors and images. These are Workbench capability declarations; the XML does not establish a live data provider or a complete export implementation.

AVIC maps this to a shared HTML5 Table Framework rather than separate bespoke tables in each module. Query Table, Points, Alarms/Events, History/Trends and Navigator should reuse common column definitions, sorting, filtering, selection, paging, field-sheet editing and export services. Data access and writes must go through typed Rust APIs and Security Core; batch edits require explicit authorization and validation. CSV/PDF generation belongs to a controlled Rust export service, not arbitrary browser filesystem access. The current AVIC entry is an integration contract only: live table providers, persistent table layouts, field editing and CSV/PDF export are not yet connected.

## Niagara `queryTable-wb` → AVIC Query Table

`queryTable-wb` is the Workbench presentation layer paired with the typed query contract from `query-rt`. Its module descriptor identifies `QueryTable`, `ColumnsProvider`, `EmptyExtent`, query source/property/linked-property editors, column-table configuration, table options, Workbench query configuration and table-view agents, plus batch field editing. The declared `HxAddQueryTableView` agent shows that a Query Table can be inserted into a page/view; separate configuration and viewing agents are permission-gated for read access.

AVIC maps this to a Query Table workspace with source/extent selection, typed property selection, configurable columns, saved table configuration, result viewing, page insertion and permission-checked batch editing. It consumes the Rust Query Engine over the canonical engineering model and must reuse the same point, history and alarm data contracts as other Workbench modules. It must not execute arbitrary SQL or let the browser access station files, sockets or runtime internals. The current Workbench exposes the Query Table catalog entry and Tools command as an integration contract only; a live table, query persistence and batch-edit commands are not implemented yet.

The Niagara descriptor lists dependencies including `query-rt`, `history-rt`, `alarm-rt`, `chart-rt`, `smartTableHx-wb`, `gx-wb`, `bajaux-rt` and `bajaux-ux`. Treat these as capability/dependency evidence, not a requirement to reproduce Niagara's Java/JavaScript implementation or copy its permission model verbatim.


## Niagara `search-ux` → AVIC Search Workbench UI

`search-ux` is the presentation layer for `search-rt`. Its descriptor identifies `QuickSearchWidget`, `SearchWidget`, `ISearchResultsWidget`, `DefaultSearchResultsWidget` and `SearchJsBuild`. The `SearchWidget` agent is attached to `SearchService` and declares the `ri` permission requirement; this supports a permission-checked, read-oriented search surface. The dependencies on `bajaux-ux`, `webEditors-ux`, `bajaScript-ux`, `js-ux`, `query-rt`, `alarm-rt`, `history-rt`, `file-rt`, `entityIo-rt` and `chart-rt` show that search UX is intended to sit across the wider Workbench, not live as a separate utility page.

AVIC maps this to one shared HTML5 Quick Search in the Workbench shell and a dedicated Search Workspace tab. The workspace submits queries through the existing Rust Engineering API tree-search endpoint; returned matches populate the docked SearchSideBar and Navigator. The scope selector currently exposes only the Project tree provider, which is the only connected provider. Provider/source filters, asynchronous task progress, paging, stable result paths and open-in-editor routing across domains remain future work. Rust enforces the user's search/read grants and provider boundaries; the browser only renders returned results. Niagara's `ri` permission is a capability clue, not an AVIC permission name to copy blindly. `SearchJsBuild` is a frontend build capability, not a reason to introduce a separate runtime or any Python dependency.

## Niagara `search-rt` → AVIC Search Service

`search-rt` defines a station-wide search service rather than a standalone search window. Its runtime contract includes `SearchService`, the provider interface `ISearchProvider`, `BqlSearchProvider`, `SearchParams`, `SearchScope`, `SearchTask`, `SearchResult`, `SearchResultSet` and `ResultsRequest`. Providers can expose searchable component spaces and BQL scopes; the task/result-set/request types indicate asynchronous execution and incremental result retrieval. The module depends on `query-rt`, `bql-rt`, `neql-rt`, `history-rt`, `chart-rt`, `entityIo-rt`, `file-rt`, `net-rt`, `control-rt`, `web-rt` and platform/runtime services.

AVIC maps this to a Rust-owned Search Service with typed, permission-filtered providers over the canonical engineering model. The existing tree search endpoint (`/tree/search`) is already used by the HTML5 Workbench through the Rust Engineering API; it is evidence of tree-search integration, not proof that every Niagara search provider exists. The target provider registry should cover project/station topology, networks and drivers, devices and points, FBD/program objects, graphics/assets, alarms/events, history/trends and schedules. Results need stable object IDs, type, display path, matched fields and paging/cursor metadata; selecting a result should navigate to the owning Workbench editor or Inspector. Query execution and authorization remain in Rust; the browser must not execute BQL/SQL directly or access station files/sockets. Current UI status is partial: tree search exists, while the unified cross-domain provider set and SearchService API are not yet implemented.


## Niagara `raster-wb` → AVIC Raster Images

`raster-wb` describes the Workbench raster/image surface. Its descriptor exposes `ImageViewer` for PNG/GIF/JPEG/SVG file types, `DirectoryThumbnails` for directory browsing, `PictureGrid`, and `Picture`. The declared agents are read-permission gated for supported image files and directory resources. Its dependencies include `gx-rt`/`gx-wb`, `file-rt`, `template-rt`, `schedule-rt`, `history-rt`, `alarm-rt`, `query-rt`, `search-rt`, and `driver-rt`, indicating that images belong to the wider station/workbench asset and graphics workflow.

AVIC maps this to a Raster Images / Asset Browser capability in the shared HTML5 Workbench: safe viewing of PNG, GIF, JPEG and SVG; directory thumbnails and image grids; reusable Picture assets for graphics/mnemoschemes. Asset metadata and authorization remain Rust-owned. Browser code must not receive arbitrary filesystem paths or direct station filesystem/socket access. Validate file type, content, size and permissions at the Rust Host boundary; SVG must be sanitized before rendering. The current branch adds the module catalog and Tools entry as an integration contract only. A live asset API, upload/import workflow, thumbnail service and raster editor are not implemented yet.


## Niagara `search-wb` → AVIC Workbench Search Integration

The `search-wb` descriptor adds the Workbench integration layer above `search-ux` and `search-rt`. It declares `FxQuickSearch` as an agent on `workbench:WbProfile` and `SearchSideBar` as a Workbench sidebar type. This distinguishes the persistent shell-level search entry point and shared results surface from the underlying search service and its UX widgets.

AVIC maps `FxQuickSearch` to the always-available HTML5 Quick Search in the Workbench shell, and `SearchSideBar` to a dockable results panel shared by Navigator and engineering editors. The current implementation has Quick Search, a Search Workspace and a docked Search Results sidebar backed by the Rust Tree Search API. Cross-domain providers remain unimplemented. Niagara's broad Workbench Java permissions (filesystem, sockets, process/runtime and clipboard) are not browser permissions to reproduce: Rust Host owns filesystem/network access and Security Core enforces scoped search/read grants. The browser receives only authorized result data.


## Niagara `bacnet-ux` + `bacnet-wb` → AVIC BACnet Workbench Contract

The supplied descriptors are Niagara `bacnet-ux` (4.7.110.32) and `bacnet-wb` (4.7.110.26). Together with the previously reviewed `bacnet-rt`, they reveal the BACnet object-specific Workbench entry points and field editors. The UX descriptor is the Bajaux integration layer; the WB descriptor declares Workbench agents and editors. Their dependencies include the shared driver, Workbench, wiresheet, PX editor, history, schedules, backup, chart, alarm, query/search, BQL/NEQL, Smart Table and query-table modules. Dependencies show framework integration, not proof that every feature appears in every BACnet view.

### 1. UX context managers

`bacnet-ux` declares three managers:

| UX manager | Attached object types |
|---|---|
| `BacnetConfigUxManager` | `BacnetConfigDeviceExt`, `BacnetConfigFolder` |
| `BacnetDeviceUxManager` | `BacnetNetwork`, `BacnetDeviceFolder` |
| `BacnetPointUxManager` | `BacnetPointDeviceExt`, `BacnetPointFolder` |

This confirms three levels of contextual UX: BACnet configuration, network/device management and point management. `BacnetJsBuild` is also declared, but the descriptor does not explain its build process.

### 2. Workbench managers and permissions

The `bacnet-wb` descriptor declares the following agents with `requiredPermissions="W"`:

| Workbench manager/view | Attached object |
|---|---|
| `BacnetConfigManager` | `BacnetConfigDeviceExt`, `BacnetConfigFolder` |
| `BacnetDeviceManager` | `BacnetNetwork`, `BacnetDeviceFolder` |
| `BacnetPointManager` | `BacnetPointDeviceExt`, `BacnetPointFolder` |
| `BacnetNiagaraLogExportManager` | `BacnetExportTable`, `BacnetExportFolder` |
| `BacnetFileExportManager` | `BacnetExportTable`, `BacnetExportFolder` |
| `BacnetExportManager` | `BacnetExportTable`, `BacnetExportFolder` |
| `SvoSubordinateManager` | `BacnetExportFolder` |
| `BacnetHistoryImportManager` | `BacnetHistoryDeviceExt` |
| `BacnetTrendMultipleView` | `BacnetTrendLogMultipleImport` |
| `BdtManager` | `BroadcastDistributionTable` |
| `FdtManager` | `ForeignDeviceTable` |
| `BacnetScheduleExportManager` | `BacnetScheduleDeviceExt` |
| `BacnetScheduleImportManager` | `BacnetScheduleDeviceExt` |

The `W` requirement is a Niagara Workbench permission declaration. AVIC must map each action to its own Security Core capability rather than granting blanket write access to the selected object. The descriptors do not reveal the exact controls, fields, dialogs or operation order inside these managers.

### 3. BACnet field editors and specialized views

The descriptor declares typed field editors, including:

- BACnet values: `BacnetAnyFE`, `BacnetAddressFE`, `BacnetBinaryPvFE`, `BacnetBitStringFE`, `BacnetDateFE`, `BacnetNullFE`, `BacnetObjectIdentifierFE`, `BacnetPriorityValueFE`, `BacnetRecipientFE`, `BacnetScaleFE`, `BacnetTimeFE`, `BacnetTimeStampFE`, `BacnetTimeValueFE`, `BacnetUnsignedFE), `BacnetWeekNDayFE`, `BacnetNotifyTypeFE`, `BacnetEventTypeFE`.
- Discovery/configuration: `DiscoveryNetworksFE`, `MultiWildcardableFieldFE`, `VirtualTuningPolicyNameFE), `WritableSlotsEditor`.
- File and history views: `BacnetHexFileEditor` on `BacnetFile`; `MultiRecordTable`/`MultiRecord`; `BacnetTrendMultipleView`.
- Other contextual views: `BacnetLearnTable), `BacnetVirtualPropertyView` on `BacnetVirtualProperty`; `ChangeTypeDialog`.

The paired `bacnet-ux` descriptor also declares runtime type extensions for BACnet objects, analog/binary/multistate/schedule types, BACnet address/bit string/date/object identifier/octet string/recipient/scale/time/unsigned/Any values, discovery networks and discovery points. This indicates a typed editing surface; it does not specify exact validation rules or editor rendering.

### 4. AVIC Workbench composition

These managers should not become separate BACnet applications or duplicate Navigator trees. Integrate them as contextual actions and workspace views over the existing shared tree:

- **Network / Device** selection → device manager, discovery/learn workspace and configuration context.
- **Configuration folder / extension** → configuration manager and typed property editors.
- **Point folder / point extension** → point manager, typed point editors and tuning properties.
- **BDT / FDT** → dedicated table views under BACnet network diagnostics.
- **History / Trend Log Multiple** → import and multi-record views using common History/Chart services.
- **Schedule** → import/export actions using common Schedule services.
- **Export folder / table** → export manager family, with explicit destination and format validation.
- **BACnet File** → constrained hex/file inspection, never unrestricted filesystem access.

Any network/device configuration mutation, point write, history import, schedule import/export, file operation or export must have explicit target scope, capability-based authorization, validation, confirmation where consequential, and audit. BACnet protocol I/O remains in C workers under Rust Supervisor; canonical model, validation, job lifecycle and UI APIs remain Rust-owned.

**Evidence boundary:** these descriptors confirm manager names, object attachments, field-editor types and Niagara permission declarations. They do not disclose the exact UI layouts or workflows. They also do not prove that the corresponding AVIC HTML5 views, Rust services, APIs or C workers are implemented.

## Niagara `bacnetUtil-rt` → AVIC BACnet Utilities Contract

The supplied descriptor is Niagara `bacnetUtil-rt` (Niagara 4.7.110.26, runtime profile `rt`), described as **Niagara BACnet Utilities**. It depends on `bacnet-rt` and the shared driver, history, schedule, alarm, query, chart, serial, platform, MS/TP and BACnet platform modules. It is a supporting utility module, not an independent BACnet driver or network profile.

### 1. Device and service capability overrides

Declared types:

- `DeviceOverride`
- `ServiceOverride`
- `ApduSizeOverride`
- `ServicesSupportedOverride`
- `RpmOverride`
- `SegmentationOverride`

These names indicate override/configuration surfaces for BACnet device/service capabilities, APDU size, supported services, RPM and segmentation. The XML does not specify precedence, negotiation, validation rules, default values or when an override is safe to apply. AVIC must not automatically weaken or fabricate device capability declarations: overrides need explicit engineer configuration, validation against observed device behavior, target scoping and audit.

### 2. Utility points and worker integration

- `PeriodicNumericPoint`: a declared periodic numeric point type; the descriptor does not expose its sampling/update algorithm.
- `PooledWorkerPoint`: a point type associated with pooled worker functionality; its lifecycle and scheduling semantics are not disclosed.

These should remain typed BACnet utility objects in the engineering model rather than being flattened into ordinary physical points without their metadata.

### 3. Communication and MS/TP metrics

Declared metric types:

- Bytes: `ReceivedBytes`, `SentBytes`.
- Messages: `ReceivedMessages`, `SentMessages`.
- Latency: `AverageLatency`.
- MS/TP: `Tokens`.

AVIC mapping: expose these as read-only diagnostics in the selected BACnet device/network Inspector and a shared Driver Diagnostics view. Where available, show trends over time through the common History/Chart services. The descriptor does not define units, reset behavior, aggregation windows, sampling frequency or whether each metric is device-, port- or station-scoped; those details must come from verified runtime contracts, not assumptions.

### 4. Message observation and forwarding

- `ForwardingWiretap`
- `ForwardedMessageSink`

These types establish a declared message observation/forwarding utility surface. They do not disclose capture filters, payload format, buffering, retention, replay or security behavior. AVIC diagnostics should be disabled by default, bounded in memory and duration, access-controlled and audited. Sensitive payloads must be redacted; wiretap must never become a browser-side packet capture or unrestricted network proxy.

### 5. Permissions and platform constraints

The descriptor declares station file-read permissions for paths named `/dev/mstp1` through `/dev/mstp6`, logging file access, broad Niagara socket permissions and runtime thread permissions. It also declares Workbench environment, socket and clipboard permissions. These are Niagara sandbox declarations, not an AVIC permission design. AVIC serial devices remain exclusively owned by Rust Supervisor through the Serial Service; no component receives broad filesystem or socket access merely because Niagara declares it.

### 6. AVIC Workbench integration

- Add a **BACnet Diagnostics** section to the existing BACnet Device/Network Inspector: communication counters, average latency, MS/TP token metrics and worker health where supported.
- Put capability overrides in a separate, permission-gated **BACnet Device Tuning** property group. Display configured value, observed capability and validation state separately; require confirmation and audit for changes.
- Keep wiretap/message forwarding under an advanced diagnostics action with explicit scope, time/size bounds, redaction and audit. Do not expose it as an ordinary always-on point.
- Reuse the common Navigator, Inspector, Property Sheet, History/Chart and Security Core. Do not create another BACnet tree or a separate utilities application.
- Implement authoritative values, validation, metric collection and capture lifecycle in Rust services; C workers provide only isolated protocol I/O under Supervisor control.

**Evidence boundary:** this Runtime descriptor confirms the named override, utility-point, metric and message-tap types and their Niagara permission declarations. It does not establish detailed algorithms, screen layouts, data units, capture format or AVIC implementation. No `bacnetUtil-wb` or `bacnetUtil-ux` descriptor was supplied, so dedicated Niagara Workbench/UX managers are unknown.

## Niagara `bacnetAlarmRouter-rt` → AVIC BACnet Alarm Routing

The supplied Niagara Europe descriptor (4.7.5) declares four types:

- `BacnetAlarmClassReassigner`
- `CustomBacnetEventProcessor`
- `NCAlarmClassReassign`
- `RoundRobinCollector`

Dependencies on `alarm-rt`, `bacnet-rt`, `driver-rt`, `control-rt` and `history-rt` place this module in the BACnet alarm/event and history pipeline. Its description explicitly concerns reassignment of alarm classes for received BACnet alarms. `RoundRobinCollector` indicates a trend-collection surface, but the descriptor does not specify its sampling algorithm or prove how it is connected to the alarm processors.

The XML does not disclose class-mapping rules, precedence, event ordering, the behavior of `NCAlarmClassReassign`, collector interval/buffering, backpressure, retry or delivery guarantees. The station permission group `LOGGING` is a Niagara permission requirement for the reassigner; it is not an AVIC authorization grant.

**AVIC mapping:** integrate the functions into the existing BACnet Event → Rust Alarm/Event Service → History pipeline. Do not create another BACnet driver, network branch or parallel alarm subsystem. Class/routing changes require Rust Security Core authorization, scoped preview, explicit confirmation and audit. Trend collection must use bounded queues, explicit sampling policy, quality propagation and backpressure behavior. Treat the converter/processor names as declared extension points, not proof of AVIC implementation.

## Niagara `bacnet-rt` → AVIC BACnet Core Runtime Contract

The supplied descriptor is Niagara `bacnet-rt` (Niagara 4.7.110.26, runtime profile `rt`), described as **Niagara BACnet Driver**. This is the shared BACnet foundation, not the OWS or AWS profile itself.

### 1. BACnet stack and network topology

The descriptor declares the following stack and link-layer types:

- Stack layers: `BacnetStack`, `BacnetClientLayer`, `BacnetServerLayer`, `BacnetTransportLayer`, `BacnetNetworkLayer`.
- Link layers: `BacnetLinkLayer`, `BacnetLinkLayerChoice`, `BacnetIpLinkLayer`, `BacnetEthernetLinkLayer`, `BacnetMstpLinkLayer`.
- IP distribution/registration: `BroadcastDistributionTable`, `BdtEntry`, `ForeignDeviceTable`, `FdtEntry`, `ForeignDeviceRegistration`.
- Network routing: `BacnetRouterEntry`, `BacnetRouterTable`, `NetworkPort`, `NetworkPriority`, `RouterStatus`.
- Station tree: `BacnetNetwork`, `BacnetDevice`, `BacnetDeviceFolder`, `BacnetObject`.

This confirms declared support surfaces for BACnet/IP, Ethernet and MS/TP link layers and the BACnet network/client/server stack. It does not establish supported BACnet revisions, exact conformance, wire implementation details or performance limits.

### 2. Discovery, jobs and operations

Declared job/configuration types include:

- Discovery: `BacnetDiscoverJob`, `BacnetDiscoverConfigJob`, `BacnetDiscoverDevicesJob`, `BacnetDiscoverPointsJob`, `BacnetDiscoverSchedulesJob`, `BacnetDiscoverTrendLogsJob`, with `DeviceDiscoveryConfig`, `DiscoveryNetworks`, `DiscoveryConfig`, `DiscoveryDevice`, `DiscoveryPoint`, `DiscoverySchedule`, `DiscoveryLog` and `DiscoveryPointTable`.
- Device/network actions: `ChangeDeviceIdJob` / `ChangeDeviceIdConfig`, `DeviceManagerJob`, `TimeSynchJob` / `TimeSynchConfig`, `WhoHasJob` / `WhoHasConfig`, `RequestConfig`.
- Schedule: `BacnetScheduleTypeChangeJob`, `BacnetScheduleImportExt`, `BacnetScheduleExport`, `BacnetScheduleDeviceExt`.
- File transfer: `ReadFileConfig`, `WriteFileConfig`.
- Other typed action/config objects: add/remove array/list element actions, priority filters, event filters, recipient lists and subordinate SVO data.

Names establish declared job/configuration types, not their exact forms, sequencing, retry/timeout behavior, cancellation guarantees or persistence semantics.

### 3. BACnet data and object model

The descriptor contains a broad typed model:

- BACnet primitive/compound data: object identifiers, addresses/bindings, arrays, bit strings, dates/times/date-times, time stamps, octet strings, unsigned values, property references/values, priority values, recipient/process/destination, event/fault parameters, read-property/read-access results and specifications, schedules and log records.
- Standard object families: analog, binary, multistate, calendar, event enrollment, file, group, loop, notification class, program, schedule, Trend Log and Trend Log Multiple.
- Enumerations: object type, property identifier, engineering units, event state/type, reliability, device status, segmentation, error class/code, abort/reject reasons, write status, backup state, communication control, reinitialized-device state, lighting and life-safety enumerations.
- Point integration: `BacnetProxyExt`, Boolean/Numeric/Enum/String proxy extensions, `BacnetPointDeviceExt`, `BacnetPointFolder`, `BacnetTuningPolicy` and `BacnetTuningPolicyMap`.
- Polling/concurrency declarations: `BacnetPoll`, `BacnetMultiPoll`, `BacnetWorker`, `BacnetWorkerPool`, `BacnetCovWorker`, `BacnetPollOrder`, balanced/random poll-order implementations and `PriorityArrayDetector`.

### 4. History, alarms, schedules and export

History types include device/history extensions, history import, numeric/boolean/enum/string/bit-string Trend Log extensions and records, COV/interval variants, remote Trend Log extensions, multiple Trend Log import, active periods and Trend Log alarm source extension. Alarm/event types include BACnet alarm device extension, event processor, event saver, event handler, hashed event buffer and event-related types.

The descriptor also declares BACnet export descriptors for analog/binary/multistate points and writable points, integer/positive-integer values, strings, loops, notification classes, files, calendars, schedules, Niagara histories and Trend Logs. These agents bind to Niagara point, schedule, alarm, file, history and BACnet Trend Log types. BACnet server-side object creator/deletor types cover objects such as calendars, schedules, notification classes, Trend Logs and event enrollments.

### 5. Dependencies and module boundaries

Dependencies include `driver-rt`, `history-rt`, `schedule-rt`, `alarm-rt`, `control-rt`, `entityIo-rt`, `query-rt`, `bql-rt`, `chart-rt`, `serial-rt`, `platSerial-rt`, `platMstp-rt`, `platBacnet-rt`, `platform-rt`, `backup-rt`, `file-rt` and `fox-rt`. It declares `bacnet-wb` and `bacnet-ux` as module parts. Dependencies show package integration, not that every BACnet object invokes every listed service.

### 6. AVIC architecture mapping

- Treat `bacnet-rt` as the common BACnet protocol/runtime foundation. Keep OWS and AWS as distinct profiles/adapters layered over it; do not merge their object models or manager contexts.
- Preserve the canonical tree: `Station → Network → Driver → Device → Points`. BACnet link-layer/network configuration belongs to the driver/network configuration; device objects, point proxies, tuning policies and discovery results remain typed.
- Build Rust-owned BACnet configuration, typed object model, discovery/job lifecycle, COV/poll scheduling, history/alarm/schedule adapters, export model and validation. C workers perform isolated protocol I/O under Rust Supervisor lifecycle/port ownership.
- BACnet MS/TP must use the shared Serial Service and exclusive Supervisor lease. BACnet/IP and Ethernet require their own validated transport bindings. No browser-side sockets or direct serial access.
- Device-ID change, time synchronization, file writes, object create/delete, schedule writes, priority writes and other device mutations require explicit Security Core capabilities, target scoping, confirmation where appropriate and audit. BACnet clock synchronization must remain disabled unless the engineer explicitly authorizes it.
- Discovery output must be staged and validated before promotion into the canonical engineering model. Do not silently overwrite configured devices or points.
- Use bounded queues, per-device isolation, cancellation, timeouts, retry policy and explicit quality/communication state. The descriptor names worker/poll types but does not disclose their actual scheduling algorithms or safe operating limits.

**Evidence boundary:** this XML confirms a substantial Niagara BACnet Runtime type inventory and its declared dependencies/module parts. It does not prove that AVIC has implemented the corresponding Rust services, C workers, protocol conformance, real device discovery, point writes, COV, trend/alarm integration or Workbench screens. The `bacnet-wb` and `bacnet-ux` descriptors are still needed to inventory the core BACnet UI managers and editors.

## Niagara `bacnetOws-rt` → AVIC BACnet OWS Driver Contract

The descriptor identifies **Niagara BACnet OWS Driver** (`bacnetOws-rt`, Niagara 4.7.110.26). It declares these runtime types:

- Network/device model: `BacnetOwsNetwork`, `BacnetOwsDeviceFolder`, `LocalBacnetOwsDevice`.
- Typed request/configuration objects: `GetESummConfig`, `GetEventInfoConfig`.
- Jobs: `GetEnrollmentSummaryJob`, `GetEventInformationJob`.
- Worker: `BacnetThreadPoolWorker`.

The job names indicate operations to retrieve an Enrollment Summary and Event Information. The descriptor does not reveal their wire-level request/response formats, config fields, target selection rules, paging, timeout/retry semantics, result persistence or event acknowledgement behavior. Do not infer those details or expand “OWS” beyond the module's declared name.

### Runtime integration signals

Dependencies include `bacnet-rt`, `platBacnet-rt`, `platMstp-rt`, `platSerial-rt`, `serial-rt`, `driver-rt`, `history-rt`, `schedule-rt`, `alarm-rt`, `backup-rt`, `query-rt`, `bql-rt`, `chart-rt`, `entityIo-rt`, `file-rt` and `fox-rt`. These indicate declared integration surfaces with the shared BACnet/serial driver stack and station services; they do not prove that every OWS job uses each service.

The descriptor declares `bacnetOws-wb` and `bacnetOws-ux` as module parts. The UX descriptor now confirms `BacnetOwsDeviceUxManager` on `BacnetOwsNetwork` and `BacnetOwsDeviceFolder`, plus `BacnetOwsJsBuild`; the Workbench manager/view inventory remains pending the `bacnetOws-wb` descriptor.

### AVIC mapping

- Model OWS as its own BACnet driver family/profile under the common `Station → Network → Driver → Device → Points` tree. Do not merge it into BACnet AWS merely because AWS depends on OWS.
- Represent Enrollment Summary and Event Information retrieval as typed, target-scoped Rust jobs. Validate configuration, device identity and permissions before dispatch; record job state, results and errors through shared job/history services where supported.
- Keep protocol I/O in an isolated C worker only after the OWS transport and wire contract are established. Rust owns scheduling, job lifecycle, validation, persistence and the canonical station model.
- Treat `BacnetThreadPoolWorker` as evidence that Niagara declares a worker type, not as proof of its concurrency limits or scheduling behavior. AVIC must use bounded queues, per-device isolation, cancellation and explicit timeouts.
- Reuse shared Alarm/Event, History, Schedule, Backup, Query and Chart services through their actual APIs; do not create parallel OWS-only subsystems.

**Evidence boundary:** this runtime descriptor confirms the named types and dependencies only. It does not prove a complete driver implementation in AVIC, detailed job semantics, or any specific Workbench screen. The `bacnetOws-wb` and `bacnetOws-ux` module-part descriptors remain necessary for the UI inventory.

## Niagara `bacnetOws-ux` → AVIC BACnet OWS UX Contract

The UX descriptor (`bacnetOws-ux`, Niagara 4.7.110.32) declares two types:

- `BacnetOwsJsBuild` (`com.tridium.bacnetOws.BBacnetOwsJsBuild`): Niagara JavaScript build integration type. The descriptor does not expose build inputs, output artifacts or bundling behavior.
- `BacnetOwsDeviceUxManager` (`com.tridium.bacnetOws.ui.device.BBacnetOwsDeviceUxManager`): Bajaux UX manager attached to both `bacnetOws:BacnetOwsNetwork` and `bacnetOws:BacnetOwsDeviceFolder`.

This confirms that Niagara supplies a context-sensitive UX manager at the OWS network and device-folder levels. It pairs with the Runtime model (`BacnetOwsNetwork`, `BacnetOwsDeviceFolder`) and indicates that the network/folder selection has a dedicated UX integration. It does **not** reveal the manager's actual views, buttons, forms, discovery workflow, device operations or point editors.

### UX dependency signals

The descriptor depends on `driver-ux`, `bacnet-ux`, `webEditors-ux`, `bajaux-ux` and `js-ux`, alongside the OWS Runtime and shared BACnet/serial services. These dependencies establish framework integration, not the exact controls rendered by the OWS manager.

### AVIC mapping

- Attach an OWS-specific context panel/action provider to the existing Navigator selection for `BacnetOwsNetwork` and `BacnetOwsDeviceFolder`. Do not create a second tree or a separate OWS application shell.
- Keep the OWS network/folder context distinct from AWS context, while reusing the shared BACnet Navigator, Inspector, Property Sheet, job views and Security Core.
- Expose Enrollment Summary and Event Information only through typed Rust jobs once their request/response semantics are verified. Do not infer UX actions solely from Runtime job names.
- Implement the browser UI in HTML5/JavaScript over Rust-owned APIs. `BacnetOwsJsBuild` is a Niagara build type, not a reason to introduce a JavaScript build runtime into AVIC's Rust core.

**Evidence boundary:** Runtime plus UX descriptors confirm the OWS object model, two job types, a worker type, `BacnetOwsDeviceUxManager` and `BacnetOwsJsBuild`. They do not establish detailed UI behavior or screen layouts. The `bacnetOws-wb` descriptor is still required to identify Workbench agents and views.

## Niagara `bacnetOws-wb` → AVIC BACnet OWS Workbench Contract

The Workbench descriptor (`bacnetOws-wb`, Niagara 4.7.110.26) declares one agent:

- `BacnetOwsDeviceManager` (`com.tridium.bacnetOws.ui.device.BBacnetOwsDeviceManager`).
- Attached to `bacnetOws:BacnetOwsNetwork` and `bacnetOws:BacnetOwsDeviceFolder`.
- Declared `requiredPermissions="W"`.

This is the Workbench-side manager for the same network/folder object types that the `bacnetOws-ux` descriptor attaches `BacnetOwsDeviceUxManager` to. The paired WB and UX descriptors therefore confirm context-manager integration at both levels of the OWS tree. They do not disclose the manager's screen layout, individual commands, forms, discovery sequence, device-add behavior or point-list columns.

### Workbench dependency signals

The declared dependencies include `driver-wb`, `bacnet-wb`, `wiresheet-wb`, `pxEditor-wb`, `backup-wb`, `history-wb`, `schedule-wb`, `chart-wb`, `alarm-rt`, `smartTableHx-wb`, `queryTable-wb`, `bql-rt`, `neql-rt`, `query-rt`, `search-rt`, `template-wb`, `tagdictionary-rt`, `platform-wb`, `nsh-wb` and the shared BACnet/serial runtime. This indicates the module is packaged against a broad set of Workbench and station capabilities; it does not prove that the OWS manager exposes every dependent feature.

### Permission and security interpretation

`requiredPermissions="W"` is Niagara's declared permission requirement for this Workbench agent. It is evidence that the agent requests write-level permission; it is not a complete list of its mutations and must not be copied as a blanket AVIC write grant. AVIC must authorize each operation separately through Security Core using actor, target object, action capability, confirmation policy and audit record. Read-only inspection must remain available without granting device-control privileges.

The descriptor also declares station Java permissions for logging file access, broad Niagara socket permissions and runtime/thread capabilities, plus Workbench permissions such as environment access, socket connect/resolve and clipboard access. These are Niagara module sandbox declarations, not instructions to grant equivalent broad privileges to AVIC. AVIC should use narrow, explicit process and network capabilities.

### AVIC Workbench mapping

- Bind an OWS-specific Device Manager view/action provider to the existing Navigator selection for `BacnetOwsNetwork` and `BacnetOwsDeviceFolder`.
- Reuse the shared Navigator tree, Inspector, Property Sheet, device lists, job queue, logs and permission dialogs. Do not create an OWS-specific shell or duplicate BACnet tree.
- Connect confirmed Runtime jobs (`GetEnrollmentSummaryJob`, `GetEventInformationJob`) to shared typed job presentation only after their input/output contracts are known. The WB descriptor does not prove these jobs are launched by this manager.
- Preserve OWS as a distinct BACnet driver family/profile; do not merge it with BACnet AWS.
- Implement all AVIC UI in HTML5/JavaScript and keep canonical state, validation, job lifecycle and authorization in Rust.

**Evidence boundary:** RT + UX + WB descriptors confirm the OWS network/device-folder types, two retrieval job types, a worker type, UX manager, Workbench Device Manager and their object attachments. The WB agent declares write permission. Exact screens, action semantics, data columns, discovery behavior and actual AVIC runtime/editor implementation remain unverified.

## Niagara `bacnetAws-rt` → AVIC BACnet AWS Driver Contract

The descriptor identifies **Niagara BACnet AWS Driver** (`bacnetAws-rt`, Niagara 4.7.110.26). Its dependency on `bacnet-rt`, plus `platBacnet-rt`, `platMstp-rt`, `platSerial-rt` and `bacnetOws-rt`, places it in the BACnet driver family. Treat it as a specialized BACnet extension/profile, not as a new unrelated protocol. Do not expand the acronym AWS without authoritative documentation.

Declared runtime model:

- Network/device objects: `BacnetAwsNetwork`, `BacnetAwsDevice`, `BacnetAwsDeviceFolder`, `LocalBacnetAwsDevice`.
- Configuration extensions and BACnet object families: `BacnetAwsConfigDeviceExt`, `BacnetAwsConfigFolder`, `BacnetAccessDoor`, `BacnetAccumulator`, `BacnetCommand`, `BacnetEventLog`, `BacnetLoadControl`, `BacnetPulseConverter`, `BacnetStructuredView`.
- Device lifecycle/control jobs: `BackupJob`, `RestoreJob`, `DeviceCommControlJob`, `ReinitializeDeviceJob`; associated typed configs and `ReinitializeCommand`.
- Object management: `BacnetCreateObjectJob`, `BacnetDeleteObjectJob`, `ObjectParameters`, `CreateObjectParameters`.
- History/event integration: `BacnetAwsDiscoverTrendLogsJob`, `BacnetAwsHistoryDeviceExt`, `BacnetEventLogImport`, `BacnetEventRecord`, `BacnetEventLogRecord`.
- Additional typed data: accumulator records/status, action commands/lists, shed level/state, VT session/session key and door value.

AVIC integration:
- Reuse the shared BACnet driver model and the canonical Network → Driver → Device → Point tree. Show AWS-specific configuration/object families as typed capabilities of a BACnet device/profile.
- Reuse the shared Rust Supervisor serial/transport ownership for BACnet/IP and MS/TP as applicable; do not create a second port owner or bypass the BACnet worker lifecycle.
- Expose Trend Log discovery through the shared History acquisition path and Event Log import through the shared Alarm/Event/History services, preserving source identity, timestamps and deduplication.
- Treat Backup/Restore as protected device lifecycle operations: inspect target and compatibility, stage/validate backup artifacts, require explicit operator confirmation, preserve rollback evidence, and audit both operations. Never silently overwrite a live device configuration.
- Communication Control and Reinitialize affect device availability/state; require elevated capability, explicit target scope, confirmation, bounded execution and audit. Create/Delete Object are configuration mutations, not ordinary point writes; require preview, object-type validation, compatibility checks and separate authorization.
- Keep Access Door, Accumulator, Load Control, Pulse Converter, Command, Event Log and Structured View semantics typed. Do not flatten them into generic writable points or infer writable capabilities from the type name.

### BACnet AWS Web Servlet / Backup Transfer

A companion `web-app` descriptor names the servlet **BacnetAws Backup Download**:

- Servlet class: `com.tridium.bacnetAws.servlets.BacnetAwsServlet`.
- Mapping: `/bacnetAws/*`.
- Multipart threshold: `10,485,760` bytes (10 MiB).
- Maximum individual file: `104,857,600` bytes (100 MiB).
- Maximum request: `209,715,200` bytes (200 MiB).
- A `CsrfProtectedFilter` is mapped to the same URL pattern and explicitly lists GET and POST.
- The multipart temporary `location` is commented out; the descriptor therefore does not establish a custom upload directory.

This confirms a web transfer surface associated with BACnet AWS backup download, but **does not reveal the servlet's route actions, request parameters, response format, authentication implementation, backup file format, or whether POST performs upload/import**. Do not invent API endpoints from the wildcard mapping.

AVIC requirements for the corresponding Rust Host transfer API:
- Keep transfer same-origin behind authenticated Station sessions and Security Core authorization; validate CSRF for state-changing requests and never treat CSRF as a substitute for authentication/authorization.
- Enforce both per-file and whole-request limits server-side (the Niagara values above are reference limits, not automatic AVIC defaults); stream large files with bounded memory and explicit timeouts.
- Use a controlled, non-public temporary directory, restrictive permissions, random server-side names, cleanup on success/failure/restart, and no client-controlled filesystem paths.
- Validate artifact identity, size, integrity and compatibility before restore; never execute or trust uploaded content. Audit actor, target device, operation, result and artifact digest without logging secrets.
- Downloads must be authorized against the selected station/device and must not expose another tenant's or station's backup.

### BACnet AWS UX descriptor (`bacnetAws-ux`)

The UX module confirms two declared types:

- `BacnetAwsJsBuild` (`com.tridium.bacnetAws.wb.BBacnetAwsJsBuild`): JavaScript build integration type. The descriptor does not reveal its build inputs, output layout or bundling rules.
- `BacnetAwsDeviceUxManager` (`com.tridium.bacnetAws.wb.BBacnetAwsDeviceUxManager`): a Bajaux UX manager registered on both `bacnetAws:BacnetAwsNetwork` and `bacnetAws:BacnetAwsDeviceFolder`.

This is concrete evidence that Niagara provides a context-sensitive UX manager at the BACnet AWS network and device-folder levels. It does **not** disclose the manager's actual views, actions, forms, discovery workflow, device operations, or point/object editors. The `bacnetAws-wb` descriptor is still needed to identify the dedicated Workbench agents and views. UX dependencies include `driver-ux`, `webEditors-ux`, `bacnetOws-ux`, `bacnet-ux`, `bajaux-ux` and `js-ux`; these are framework/integration dependencies, not proof that every feature in those modules appears in the AWS manager.

AVIC mapping:
- Attach an AWS-specific context panel/action provider to the existing Navigator selection when the selected object is a `BacnetAwsNetwork` or `BacnetAwsDeviceFolder`. Do not create a second tree or a separate application shell.
- Keep network-level and folder-level actions scoped to the selected canonical object. Device-specific operations must resolve an explicit device target and pass Security Core authorization, preview/confirmation and audit checks.
- Build the UI with the existing HTML5/JavaScript Workbench and Rust-owned APIs; `BacnetAwsJsBuild` is a Niagara build type, not a reason to introduce a JavaScript build runtime into AVIC's Rust core.
- Do not invent the UX manager's menu items or editor fields until the `bacnetAws-wb` descriptor or further evidence supplies them.

## Niagara `bacnetMigrator-wb` → AVIC BACnet Migration Workbench

The descriptor identifies three converter types:

- `BacnetWsToAwsConverter` — conversion from the BACnet WS model toward BACnet AWS.
- `BacnetLinkLayerConverter` — BACnet link-layer conversion.
- `BacnetTrendLogAlarmSourceExtConverter` — conversion of the Trend Log Alarm Source extension.

The module description is **Niagara BACnet Migration**. Its dependencies include `bacnetAws-rt`, `bacnet-wb`, `bacnetOws-rt`, `migrator-wb` / `migration-rt`, `niagaraDriver-rt`, `niagaraVirtual-rt`, `program-wb`, `backup-wb`, `platCrypto-wb/rt`, `ldap-rt`, `alarmOrion-rt`, `history-wb/rt`, `report-rt`, `rdb-rt` and `rdbMySQL-rt`. These are declared integration dependencies; they do not prove that all are used by each converter or that database, LDAP, reporting or alarm migration is performed.

### What this establishes — and what it does not

This is a Workbench conversion/migration module, not a BACnet protocol driver, network manager or proof of a BACnet WS runtime. The three converter class names establish conversion responsibilities at a high level. The descriptor does **not** disclose:
- the converter algorithms or exact source/target property mappings;
- supported Niagara/BACnet versions and compatibility rules;
- whether conversion is lossless or reversible;
- how unsupported objects, references, schedules, alarms or histories are handled;
- whether conversion runs as a wizard, batch job or per-object action;
- transaction, rollback, backup or execution ordering.

### AVIC implementation contract

Add a dedicated **BACnet Migration** workspace command, but keep it inside the shared Workbench and canonical Station model. The safe AVIC workflow should be:

1. Select and inspect the source BACnet WS configuration and target BACnet AWS station/network.
2. Build a read-only migration inventory and compatibility report.
3. Show a preview of every proposed object/type/property transformation, including unsupported and lossy items.
4. Convert into an isolated staging model; do not mutate the live Station tree during conversion.
5. Run Rust validation, reference-integrity checks and target-driver compatibility checks.
6. Require an explicitly authorized engineer to approve and apply the staged change.
7. Record source/target identities, converter version, changes, warnings, rejected items, operator and result in the audit trail; provide a recovery/backup path before applying.

Implement the conversion engine in Rust against explicit, versioned mapping rules. Preserve source data and unknown fields where possible; never silently discard unsupported properties or invent defaults. Do not port Niagara Java converter code or introduce Python. Keep the three converter responsibilities separate so each can have independent fixtures and compatibility tests.

**Evidence boundary:** the WB descriptor confirms only these three converter type declarations and module dependencies. It does not confirm the actual UI layout, wizard steps, conversion behavior, mapping rules or runtime execution. AVIC catalog entry documents the capability contract; no working migration engine or UI is claimed yet.

### BACnet AWS Workbench descriptor (`bacnetAws-wb`)

The Workbench module confirms three agents and their exact attachment types. Each declares `requiredPermissions="W"`:

| Agent | Attached Niagara type | AVIC Workbench responsibility |
|---|---|---|
| `BacnetAwsConfigManager` | `BacnetAwsConfigDeviceExt`, `BacnetAwsConfigFolder` | AWS device configuration and configuration-folder context |
| `BacnetAwsHistoryImportManager` | `BacnetAwsHistoryDeviceExt` | History import workflow for an AWS history-enabled device |
| `BacnetAwsDeviceManager` | `BacnetAwsNetwork`, `BacnetAwsDeviceFolder` | Network and device-folder management |

This pairs with the UX-side `BacnetAwsDeviceUxManager`, also attached to `BacnetAwsNetwork` and `BacnetAwsDeviceFolder`. Therefore the same network/folder selection has both a Bajaux UX manager and a Workbench device manager. The descriptors establish the agents and their attachment points, **not** their exact tabs, forms, buttons, job launch sequences, table columns or editor layouts.

The declared Workbench dependencies are notable integration signals:
- `bacnet-wb` / `bacnetOws-wb`: reuse the BACnet and OWS Workbench layers rather than treating AWS as a standalone driver shell.
- `backup-wb`: backup/restore Workbench integration.
- `history-wb`: history management/import UI.
- `smartTableHx-wb`, `queryTable-wb`, `bql-rt`, `neql-rt`, `query-rt`, `search-rt`: table/query/search integration surfaces.
- `wiresheet-wb`, `pxEditor-wb`, `schedule-wb`, `chart-wb`, `template-wb`, `tagdictionary-rt`: shared engineering capabilities available to the module.
These dependencies do not prove that every dependency is surfaced by each AWS agent.

**Permission interpretation:** `requiredPermissions="W"` is the Niagara agent's declared write permission requirement. AVIC must map each operation to explicit Security Core capabilities and audit it; do not collapse this into a blanket administrator bypass.

AVIC implementation mapping:
1. In the existing Navigator, selecting `BacnetAwsNetwork` or `BacnetAwsDeviceFolder` resolves both the UX/device-manager context; show one integrated AWS workspace, not duplicate windows.
2. Selecting `BacnetAwsConfigDeviceExt` or `BacnetAwsConfigFolder` opens the configuration manager surface.
3. Selecting `BacnetAwsHistoryDeviceExt` opens the History Import surface, backed by shared History/Alarm services and a bounded, auditable job.
4. Reuse shared Backup, BACnet, History, Smart Table, Query and Search components where their actual APIs support the operation; do not create AWS-only copies of generic editors.
5. Keep device configuration, history import, backup/restore and device lifecycle commands separately permissioned and auditable.

**Evidence boundary:** the `bacnetAws-rt`, `bacnetAws-ux` and `bacnetAws-wb` descriptors plus the backup-transfer `web-app` descriptor are available. The UX and WB descriptors confirm `BacnetAwsDeviceUxManager`, `BacnetAwsConfigManager`, `BacnetAwsHistoryImportManager`, `BacnetAwsDeviceManager` and their attachment types; they do not establish detailed screen layouts, property fields, menu labels, table columns or interaction sequences. The agent inventory is verified, but detailed UI behavior remains unverified. The broad dependencies are integration surfaces, not proof that every dependency is used by each AWS view.

**AVIC status:** the AWS runtime contract is now mapped in the shared driver catalog. No dedicated AVIC AWS screens, Rust adapter, BACnet AWS command jobs, backup/restore pipeline or AWS-specific C worker behavior is claimed as implemented.

## Niagara `ccn-rt` → AVIC CCN Driver Contract

The descriptor identifies a Niagara CCN Driver and declares a substantial runtime model:

- Network/device hierarchy: `CcnNetwork`, `CcnDevice`, `CcnDeviceFolder`, `CcnTunnelHelper`, `CcnUnsolicitedReceive`.
- Discovery/learning and creation jobs: `CcnLearnDevicesJob` / `CcnAddDevicesJob`, matching Learn/Add pairs for data points, data tables, FID points, PIC points and tables.
- Point model: input/output proxies, numeric/boolean/enum/string writable points, non-forcable proxy, FID output proxy, point tuning policy and device extension.
- Data models: controller, point, byte, bridge, table, alarm-history and time-schedule entries/lists; FID/PIC/POC/data/alarm-history tables and table groups.
- Protocol metadata: device/data/table types, baud rate, discrete states, force status, alarm state/status/level, unit mapping and table formats.

The dependency on `platCcn-rt` is a platform-specific integration dependency. The XML does not provide the wire protocol, frame format, transport details, supported controller models, licensing terms or the semantics of each Learn/Add job. Do not infer these from type names alone.

AVIC mapping:
- Represent CCN as a distinct driver family under the canonical `Station → Networks → Network → Driver → Device → Point` tree. Keep it separate from BACnet and Modbus.
- Reuse shared driver infrastructure: manifests, device identity, point ownership, command authorization, history/alarm/schedule services and Batch Job execution where those contracts are applicable.
- Model Learn/Add operations as typed, bounded discovery/configuration jobs with explicit target scope, preview, validation, cancellation, audit and no automatic promotion of unverified observations into canonical Devices/Points.
- Preserve protocol-specific point capabilities: read-only input proxies, writable numeric/boolean/enum/string points, non-forcable points and FID output semantics must not be flattened into generic writable values. Force/write operations require explicit per-point capability and Security Core authorization.
- Keep CCN-specific table/FID/PIC/POC data structures in a protocol adapter; map only verified fields into shared History, Alarm, Schedule and Point services.
- The runtime descriptor is not a driver implementation recipe. AVIC requires a lawful protocol specification and supported transport details before implementing an isolated C worker. Do not add a guessed parser or advertise CCN as supported.
The companion `ccn-wb` confirms these object-specific Workbench agents (all declare Niagara `requiredPermissions="r"`):

| Niagara Workbench agent | Attached object | AVIC Workbench responsibility |
|---|---|---|
| `CcnNetworkView` | `CcnNetwork` | CCN network overview and network-level actions |
| `CcnDeviceManager` | `CcnNetwork`, `CcnDeviceFolder` | Device discovery/management and folder navigation |
| `CcnDataPointsListManager` | `CcnDataTableWithTimeSchedule`, `CcnDataTable` | Data-point list for data tables |
| `CcnFidPointListManager` | `CcnFidTableWithTimeSchedule`, `CcnFidTable` | FID point list |
| `CcnPointListManager` | `CcnPicTable` | PIC point list |
| `CcnTableManager` | `CcnPointDeviceExt`, `CcnPointFolder`, `CcnTableGroup` | Point/table grouping and management |
| `CcnDataTableManager` | `CcnPocTable` | POC/data-table view |
| `CcnAlarmHistoryManager` | `CcnAHTable` | Alarm-history view |
| `CcnTimeScheduleManager` | `CcnFidTableWithTimeSchedule`, `CcnDataTableWithTimeSchedule` | Time-schedule view |

These declarations confirm the object-to-view attachments, not the exact columns, buttons, discovery sequence or editor behavior. The broad dependency list (Wire Sheet, PX Editor, Smart Table, Chart, Query, Search, Template, Backup, Schedule, PDF and shared Workbench modules) indicates integration points; it does not prove that every dependency is used by every CCN view.

AVIC should present these as contextual views within the same Workbench, not as a second CCN-only shell. The generic Navigator and Inspector remain shared; the selected CCN object chooses its specialized manager/view. Read access in Niagara's agent metadata does not grant AVIC write/force permission. Mutations and device commands require separate Security Core authorization and audit.

**AVIC status:** Runtime and Workbench contracts are now both mapped in the unified module catalog. The AVIC CCN screens, Rust adapter, C worker, discovery implementation and point mapping are not yet implemented; catalog metadata is not driver readiness.

## Niagara serial-rt → AVIC Serial Port Service

The `serial-rt` descriptor defines the Baja serial API: `ISerialService`, `ISerialPort`, `SerialFlowControlMode`, `SerialBaudRate` / `BaudRate`, `SerialDataBits`, `SerialParity`, `SerialStopBits`, `SerialHelper` and `ISerialHelperParent`. These are shared transport primitives for serial protocol drivers, not a BACnet- or Modbus-specific configuration model.

AVIC maps this to a Rust-owned Serial Port Service. The Rust Supervisor is the sole owner of physical-port leases and must serialize acquisition, hold, release, restart and OS-level reap. BACnet MS/TP and Modbus RTU consume the same lease lifecycle while keeping protocol framing and state in their isolated C workers. Configuration must validate baud rate, data bits, parity, stop bits and flow control against the selected adapter/driver. On Linux use an inherited UART file descriptor with exclusive access; on Windows use a supervised exclusive handle. A worker must never independently open a port outside the lease handshake.

The `serial-wb` descriptor supplies one concrete Workbench type: `FlowControlModeFE`, an editor agent for `SerialFlowControlMode`. AVIC maps this editor responsibility to the Property Sheet; the selectable flow-control modes must be constrained by the Rust Serial Service and the capabilities of the selected adapter. This descriptor does not define a complete serial-port manager screen. The Workbench entry remains an integration-status view until a real Rust serial API and port-management UI are connected. Niagara's station socket, filesystem and runtime permissions are not copied into the browser.


## Niagara `modbusCore-rt` → AVIC Modbus Core (Client / Server)

The descriptor declares a shared Modbus model: `ModbusNetwork`, `ModbusDevice`, `ModbusConfig` and `FlexAddress`; address/data/register/status enums; and common point types/proxy extensions for Boolean, Numeric, String, EnumBits and RegisterBit values. It also declares client and server families in the same runtime module.

**Client side:** `ModbusClientNetwork`, `ModbusClientDevice`, `ModbusClientPollGroup`, `DevicePollConfigTable` / `DevicePollConfigEntry`, preset coil/register components and typed client proxy extensions (Boolean, EnumBits, NumericBits, Numeric, RegisterBit and String). `ModbusClientPointDeviceExt` and `ModbusClientPointFolder` define point-container types. This is evidence of a client model with polling configuration, presets and typed point bindings; it does not disclose actual polling/coalescing algorithms, scheduling guarantees or write behavior.

**Server side:** `ModbusServerNetwork`, `ModbusServerDevice`, `ModbusRegisterRangeTable` / `ModbusRegisterRangeEntry`, `ModbusServerPointDeviceExt` and `ModbusServerPointFolder`, plus Boolean/Numeric/RegisterBit server proxy extensions. This confirms a server-side model for exposing configured register ranges and points. The XML does not define how register ranges map to runtime memory, collision handling, update consistency or network listener behavior.

**Shared configuration vocabulary:** `AddressFormatEnum`, `DataByteOrderEnum`, `DataSourceEnum`, `DataTypeEnum`, `DeviceDataModeEnum`, `ModbusDataModeEnum`, `RegisterTypeEnum`, `RegisterTypesEnum`, `StatusTypeEnum`, `CommStatus`, `ModbusClientExceptionStatus`, `ModbusClientConfig`, `ModbusFileRecord`, `ModbusStringRecord` and client/server record/config types. These names identify typed configuration concepts, but do not specify exact enum values, byte packing, address offsets, function codes or file-record wire semantics.

**AVIC architecture:** one Rust-owned Modbus Core defines canonical network/device/point/config types, validation and typed register/address semantics. Keep two explicit roles above it: Modbus Client (read/write external devices) and Modbus Server (publish selected AVIC points/register ranges to external clients). They share the core model but must not share role-specific permissions or accidentally expose every station point. Every server-published range needs explicit mapping, scope, authorization and audit policy. C workers perform protocol I/O only under Rust Supervisor lifecycle/fencing; physical serial access, where a selected transport requires it, goes through the Supervisor-owned exclusive serial lease. The Niagara dependency on deprecated `basicDriver-rt` is not an AVIC foundation and must not be ported.

**Transport boundary:** this descriptor does not prove TCP, RTU or any particular link layer. It also does not establish function codes, exact address offsets, byte/word order algorithms, poll grouping/coalescing, retry/timeout policy, discovery, concurrency limits or conformance. Those must be obtained from the concrete transport/profile descriptors and verified implementation/tests. The AVIC Modbus Core, Client/Server adapters and functional editors are not yet confirmed as implemented; this catalog entry records the Niagara contract only.

## Niagara `snmp-rt` → AVIC SNMP Driver and Agent Workspaces

The runtime descriptor declares a broad SNMP object model:

- Network/device hierarchy: `SnmpNetwork`, `SnmpNetworkObject`, `SnmpDevice`, `SnmpDeviceFolder`.
- Agent/server side: `SnmpAgent`, `SnmpMipServer`, `SnmpAgentPointDeviceExt`, `SnmpAgentPointFolder` and typed Agent proxy extensions.
- Polling and external points: `SnmpPollScheduler`, `SnmpPointDeviceExt`, `SnmpPointFolder`, `SnmpProxyExt` and Boolean/Numeric/String/Enum proxy types.
- MIB discovery: `MibListEntry`, `MibListTable`, `CreateMibParameters`, `SnmpWalkMibJob`, `SnmpTableWalkMibJob`.
- Traps/alarms: `SnmpAlarmDeviceExt`, `TrapType`, `SnmpRecipient`.
- Tables and export: `SnmpTable`, `SnmpSequence`, `SnmpSequenceElement`, `SnmpTableRow`, `SnmpExportFolder`, `SnmpExportTable` and typed Boolean/Enum/Numeric/String exports.
- Configuration/value types: `SnmpVersions`, `SnmpAccessEnum`, `SnmpVariableTypeEnum`, agent default-value types and network-manager configuration/list types.

This establishes two distinct functional roles: collect and monitor values from external SNMP devices, and expose selected local values through an SNMP Agent. Keep these roles separate in the Station tree and contextual workspaces. MIB discovery, Trap intake, Agent point configuration and SNMP export are separate workflows; they should reuse the common Navigator, point model, Inspector, Property Sheet, tables, jobs and security services rather than creating a second Workbench shell.

The descriptor does not disclose supported SNMP versions in detail, v1/v2c/v3 security behavior, USM credential handling, OID mapping semantics, polling/retry/coalescing algorithms, trap listener lifecycle, MIB file format/validation, table indexing semantics, access-control rules or exact editor layouts. Type names alone do not establish those contracts.

**AVIC mapping:** use a dedicated SNMP adapter and isolated C worker for protocol I/O, supervised by Rust. Rust owns the canonical point model, polling schedule, quality/state and job lifecycle. Keep SNMPv3 credentials in SecretStore; never expose community strings or USM secrets to browser state/logs. Enforce endpoint allowlists, network ACLs, bounded polling/trap queues, timeouts and per-OID read/write authorization. Treat received traps as untrusted input, validate source and payload, rate-limit and audit them. Do not port Niagara's deprecated `basicDriver-rt` framework or its broad Java socket/file/thread permissions. This descriptor confirms Niagara runtime types, not a working AVIC SNMP worker, manager, MIB browser or Trap service.

## Niagara `snmp-wb` → AVIC SNMP Workbench Managers

The Workbench descriptor confirms the following contextual managers and editors, attached to the existing `snmp-rt` object model:

- `SnmpDeviceManager`: `SnmpNetwork` and `SnmpDeviceFolder`.
- `SnmpPointManager`: `SnmpPointDeviceExt` and `SnmpPointFolder`.
- `SnmpObjectManager`: `SnmpObjectDeviceExt`.
- `SnmpTableManager`: `SnmpTable`.
- `SnmpAgentPointManager`: `SnmpAgentPointDeviceExt` and `SnmpAgentPointFolder`.
- `SnmpTrapManager`: `SnmpAlarmDeviceExt`.
- `SnmpExportManager`: `SnmpExportTable` and `SnmpExportFolder`.
- Supporting UI types: `SnmpMgrTable`, `SnmpPointMgrTable`, `MibListDialog`, `MibPathDialog` and `SnmpAutoMibOptions`.
- Agent plugins: `SnmpAgentDefaultValuePlugin` on `SnmpAgentDefaultValue`, and `NetworkManagerConfigurationPlugin` on `NetworkManagerConfiguration`.

This establishes separate Workbench entry points for external device management, external points, SNMP objects and tables, local Agent points, incoming Trap/alarm management, exported local values, and MIB selection/options. Keep the external polling/client side distinct from the local SNMP Agent/server side. These are contextual views within the shared Workbench, not separate shells or duplicate SNMP drivers.

Every listed manager agent declares `requiredPermissions="r"`. This is Niagara descriptor metadata only; it does not grant write access in AVIC. Rust Security Core must authorize every mutating command independently and enforce object scope, confirmation and audit. The descriptor names managers and dialog types but does not disclose exact columns, commands, layouts, MIB parser/import semantics, OID mapping, supported SNMP security levels, SNMPv3 USM handling, polling behavior or Trap listener lifecycle. Dependencies on backup, schedules, charts, PDF, query tables, templates, tags and search identify integration surfaces, not proof that those features are implemented inside each manager.

**AVIC mapping:** add these as contextual routes in the existing HTML5 Navigator/Workspace, reusing shared point tables, Inspector, Property Sheet, dialogs, jobs, alarms and export services. MIB operations must stage and validate imported definitions before applying them to the canonical model. Keep community strings and SNMPv3 USM secrets in SecretStore, never browser state or logs. Validate and rate-limit incoming Traps, apply source ACLs, and audit accepted/rejected events. Do not port Niagara's broad Java permissions or deprecated `basicDriver-rt`. The combined RT+WB descriptors describe Niagara's contract; they do not prove the AVIC managers, MIB browser, Trap service or Agent UI are implemented.

## Niagara `snmpMigrator-wb` → AVIC SNMP Network Migration

The descriptor declares exactly one converter type: `SnmpNetworkConverter` (`com.tridium.snmpMigrator.BSnmpNetworkConverter`). Its dependencies include `migration-rt`, `converters-rt`, `snmp-rt` and `snmp-wb`, identifying it as a Workbench migration utility associated with the SNMP network model, not as another runtime driver or transport profile.

The XML does not specify source/target configuration versions, property mappings, default handling, unsupported fields, lossy transformations, reversibility, conflict resolution, transaction boundaries or rollback behavior. The converter type name alone does not establish that migration is complete or lossless.

**AVIC mapping:** expose this under a separate **Migration / Import** command for SNMP networks, not as a new Station driver node. Inventory the source configuration read-only, stage the proposed result outside the canonical engineering model, show a before/after diff and unsupported/lossy fields, validate network/device/point references and security settings, then require explicit engineer approval before applying. Record an audit event and provide rollback/recovery. Build fixtures and round-trip tests before claiming compatibility. Do not port Niagara's broad Java permissions or deprecated `basicDriver-rt`; all mutations remain under Rust Security Core.

## Niagara `modbusTcp-wb` → AVIC Modbus TCP and Gateway Managers

The Workbench descriptor declares exactly two managers:

- `ModbusTcpDeviceManager`, attached to `modbusTcp:ModbusTcpNetwork` and `modbusTcp:ModbusTcpDeviceFolder`.
- `ModbusTcpGatewayDeviceManager`, attached to `modbusTcp:ModbusTcpGateway` and `modbusTcp:ModbusTcpGatewayDeviceFolder`.

Both agents declare `requiredPermissions="r"`. This confirms two contextual Workbench entry points: the standard TCP network/device-folder manager and a distinct Gateway/device-folder manager. It does not disclose their exact layouts, columns, commands, endpoint fields, gateway routing, device creation/removal, bulk editing, register mapping, backup/restore sequence or write workflow.

The dependency list identifies shared integration surfaces: `modbusCore-wb`, `smartTableHx-wb`, `wiresheet-wb`, `pxEditor-wb`, `backup-wb`, `schedule-wb`, `template-wb`, `tagdictionary-rt`, `search-rt`, `queryTable-wb`, `chart-wb`, `pdf-wb` and common Workbench/Bajaux infrastructure. These are dependency/integration clues, not proof that every feature is embedded in either manager. AVIC should reuse shared editors and services when supported by the selected object's Rust API.

**AVIC mapping:** expose two contextual HTML5 views under the same Navigator/Workspace: standard Modbus TCP Network Manager and Modbus TCP Gateway Manager. Both reuse shared Inspector, Property Sheet, point tables and the common Rust Modbus Core; do not merge their distinct object models. C worker performs socket I/O, Rust Supervisor owns process lifecycle/fencing and bounded resources. Agent `requiredPermissions="r"` is Niagara metadata, not an AVIC write grant: Rust Security Core must authorize each mutation independently, with explicit scope, confirmation and audit for register writes and device configuration. Enforce endpoint validation, network ACLs, connection limits and timeouts. No AVIC TCP/Gateway manager implementation is verified by this descriptor.

## Niagara `modbusTcpSlave-wb` → AVIC Modbus TCP Slave Manager

The Workbench descriptor declares exactly one manager type: `ModbusTcpSlaveDeviceManager`. Its agent is bound to `modbusTcpSlave:ModbusTcpSlaveNetwork` and `modbusTcpSlave:ModbusTcpSlaveDeviceFolder`, with `requiredPermissions="r"`. This confirms a contextual manager entry point for the TCP Slave network and device folder. It does not establish the exact screen layout, table columns, commands, create/delete flow, register mapping editor, bulk operations or backup/restore sequence.

The dependency list identifies shared integration surfaces: `modbusCore-wb`, `smartTableHx-wb`, `wiresheet-wb`, `pxEditor-wb`, `backup-wb`, `schedule-wb`, `template-wb`, `tagdictionary-rt`, `search-rt`, `queryTable-wb`, `chart-wb`, `pdf-wb` and common Workbench/Bajaux infrastructure. Dependencies are not proof that all those tools are embedded in this manager; AVIC should reuse the shared editors/services where the selected object and workflow require them rather than clone a Slave-specific shell.

**AVIC mapping:** show `ModbusTcpSlaveDeviceManager` as a contextual view for a selected TCP Slave network or device folder in the common Navigator/Workspace. Reuse shared point tables, Inspector, Property Sheet, Wire Sheet, schedules, history and backup services only where their Rust APIs support the selected object. Treat `requiredPermissions="r"` as Niagara agent metadata, not an AVIC write grant: Rust Security Core authorizes each command independently, with explicit scope, confirmation and audit for register writes and other mutations. Exact manager behavior remains unknown until more Niagara implementation evidence or representative workflows are available. No AVIC TCP Slave manager is verified as implemented.

## Niagara `modbusTcpSlave-rt` → AVIC Modbus TCP Slave Runtime Profile

The runtime descriptor declares three types: `ModbusTcpSlaveNetwork`, `ModbusTcpSlaveDevice` and `ModbusTcpSlaveDeviceFolder`. It includes `modbusTcpSlave-wb` as its Workbench module part and depends on `modbusCore-rt`, `serial-rt` and legacy `basicDriver-rt`.

Keep this object family distinct from `modbusSlave-rt` (`ModbusSlaveNetwork/Device/DeviceFolder`) and from `modbusTcp-rt` (`ModbusTcpNetwork/Device` plus TCP Gateway types). The separate Niagara module/type namespace confirms distinct runtime profiles; it does not prove the wire-level difference from Modbus Core Server. The descriptor does not disclose bind/listen endpoint properties, unit-id handling, register mapping, supported function codes, read/write semantics, connection limits, socket lifecycle, concurrency or security behavior. Dependency on `serial-rt` does not prove that the TCP Slave profile uses serial transport.

**AVIC mapping:** model a separate Modbus TCP Slave transport adapter and Navigator branch over the shared Rust Modbus Core and common HTML5 Workbench. Keep the Slave role's exposed-register configuration and write authorization separate from client-side polling. C worker owns socket I/O only; Rust Supervisor owns worker lifecycle, fencing, restart and resource limits. Enforce endpoint binding policy, network ACLs, bounded client connections, timeouts, per-register write permissions and audit. Do not port Niagara `basicDriver-rt` as an AVIC runtime base. This XML confirms the Niagara runtime object family, not a functioning AVIC adapter.

## Niagara `modbusTcpSlaveMigrator-wb` → AVIC Modbus TCP Slave Migration

The Workbench descriptor declares exactly one type: `ModbusTcpSlaveConverter`. Its dependencies include `modbusTcpSlave-rt` and `modbusTcpSlave-wb` (the legacy source family), `modbusCore-rt/wb`, `migration-rt` and `converters-rt`. This establishes a migration/conversion component associated with the legacy Modbus TCP Slave model, not a new driver, network, TCP Gateway or live protocol endpoint.

The descriptor does not specify source/target object mappings, supported source versions, property conversion rules, dropped/unsupported fields, reversibility, validation, conflict handling, transaction boundaries or wizard steps. Dependency presence does not prove which Core types are the conversion target or that conversion is lossless.

**AVIC mapping:** provide a separate Migration/Import workspace command, not a permanent node in the runtime Driver Tree. The workflow should inventory the source read-only, produce a compatibility report, stage converted objects outside the canonical model, show a before/after diff and unsupported/lossy fields, validate references and point bindings, then require explicit engineer approval before applying changes. Record source artifact, converter version, decisions and audit trail; provide rollback/recovery. Preserve the original input. Lossless conversion must not be claimed until representative fixtures and round-trip/semantic tests establish it. No AVIC Modbus TCP Slave converter or migration wizard is verified as implemented by this descriptor mapping.

## Niagara `modbusTcp-rt` → AVIC Modbus TCP Transport Profile

The module descriptor identifies the driver as `ModbusTcp Driver` and declares seven types:

- Standard TCP branch: `ModbusTcpNetwork`, `ModbusTcpDevice`, `ModbusTcpDeviceFolder`.
- Gateway branch: `ModbusTcpGateway`, `ModbusTcpGatewayDevice`, `ModbusTcpGatewayDeviceFolder`.
- Socket state type: `SocketStatusEnum`.

This confirms that Niagara models an ordinary Modbus TCP network and a distinct TCP Gateway object family. The descriptor depends on `modbusCore-rt`, `serial-rt` and legacy `basicDriver-rt`, and declares `modbusTcp-wb` as its Workbench module part. It does not disclose endpoint property names, default port, gateway routing semantics, socket state transitions, reconnect policy, timeouts, concurrency limits, polling behavior or register/function-code details. Do not infer those contracts from type names or dependency presence. The Workbench manager bindings must be taken from `modbusTcp-wb`, not guessed from the runtime descriptor.

**AVIC mapping:** implement a distinct Modbus TCP transport adapter over the shared Rust Modbus Core. In the common Navigator, represent the standard branch as Network → Devices → Points and the gateway branch as Gateway → Gateway Devices → Points, with shared Inspector/Property Sheet and point managers where the later WB descriptor confirms reuse. C worker performs socket I/O only; Rust Supervisor owns process lifecycle, fencing and bounded restart. Validate endpoint configuration, enforce network ACLs, bound connections and timeouts, and keep credentials in SecretStore. The presence of `serial-rt` in Niagara dependencies does not prove this TCP profile uses a serial transport. This descriptor alone does not prove a complete AVIC TCP manager or runtime adapter is implemented.

## Niagara `modbusSlave-rt` → AVIC Modbus Slave Profile

The descriptor declares three runtime types: `ModbusSlaveNetwork`, `ModbusSlaveDevice` and `ModbusSlaveDeviceFolder`. It also declares a module part `modbusSlave-wb`, so a dedicated Workbench descriptor exists and should be inspected separately. Dependencies include `modbusCore-rt` and `serial-rt`, plus Niagara's legacy `basicDriver-rt` framework.

Do not merge this family into `modbusCore-rt`'s `ModbusServerNetwork` / `ModbusServerDevice` solely because both names imply a server/slave role. The descriptor proves distinct Niagara object types and a separate Workbench module, but it does not explain their protocol equivalence, register mapping, function codes, addressing, transport, listener lifecycle, concurrency, or differences from the Core Server family. It is also distinct from `modbusAsync-rt`'s `ModbusAsyncNetwork` / `ModbusAsyncDevice` family.

**AVIC mapping:** retain a distinct Modbus Slave adapter/profile and Navigator node family over the shared Rust Modbus Core. Reuse the same HTML5 Workbench shell, Inspector, Property Sheet, table infrastructure and Security Core; do not fork another application. Keep role-specific configuration and permissions isolated. C workers perform protocol I/O only under Rust Supervisor lifecycle/fencing; serial access, if the selected transport requires it, must use the Supervisor-owned exclusive lease. Do not port Niagara's deprecated `basicDriver-rt` as an AVIC runtime foundation. The Slave runtime adapter and functional Workbench editor are not yet confirmed as implemented; this section records the declared Niagara object family and dependency boundary.

## Niagara `modbusSlave-wb` → AVIC Modbus Slave Workbench

The descriptor declares exactly one Workbench manager: `ModbusSlaveDeviceManager`. Its agent is bound to both `modbusSlave:ModbusSlaveNetwork` and `modbusSlave:ModbusSlaveDeviceFolder`, with `requiredPermissions="r"`. This confirms a shared manager entry point for the Slave network and device-folder objects, with the stated Niagara read-permission requirement. It does not disclose the manager's commands, table columns, create/delete/learn operations, dialogs, context menus or write authorization.

The module explicitly depends on `modbusCore-wb` as well as `modbusCore-rt`. This is strong evidence that the Slave Workbench reuses the shared Modbus Core Workbench layer rather than defining a fully separate set of point managers and editors. It does not prove which Core manager is invoked for a particular Slave object; that requires additional type bindings or behavior documentation. The dependency list also includes shared driver, wiresheet, PX, schedule, backup, Smart Table, query, tag and search modules, but those dependencies alone do not prove that their editors are embedded in the Slave manager.

**AVIC mapping:** add a Slave-specific manager route for selected `ModbusSlaveNetwork` and `ModbusSlaveDeviceFolder` nodes inside the existing HTML5 Workbench. Reuse shared navigation, tables, Inspector, Property Sheet, point editors and Rust Security Core. Keep the Slave object family distinct from Modbus Core Server and Modbus Async until protocol behavior is established. Rust owns the model and command authorization; C workers perform I/O under Rust Supervisor lifecycle/fencing, and serial access uses the Supervisor-owned lease when required by the eventual transport. The functional AVIC Slave manager/backend is not yet verified as implemented.

## Niagara `modbusCore-wb` → AVIC Modbus Core Workbench

The Workbench descriptor declares five UI types:

- `FlexAddressFE` — an agent bound to `modbusCore:FlexAddress`, with `requiredPermissions="r"`. This confirms a property field editor association for the typed flexible address object; it does not disclose the displayed controls, accepted syntax, validation or address conversion rules.
- `ModbusDeviceManager` — declared as a Workbench type, but this descriptor does not show an `agent` binding.
- `ModbusPointManager` — declared as a Workbench type, but this descriptor does not show an `agent` binding.
- `ModbusClientPointManager` — agent bound to `ModbusClientPointDeviceExt` and `ModbusClientPointFolder`, with `requiredPermissions="r"`.
- `ModbusServerPointManager` — agent bound to `ModbusServerPointDeviceExt` and `ModbusServerPointFolder`, with `requiredPermissions="r"`.

This establishes distinct Workbench manager entry points for Client-side and Server-side point containers, alongside a common point manager and a FlexAddress field editor. It does not disclose the managers' commands, table columns, context menus, add/learn/remove workflows, dialogs, sorting, batch operations or write authorization. In particular, the `requiredPermissions="r"` values are the Niagara agent metadata shown here; AVIC must implement command-specific authorization in Rust Security Core and must not assume that a read requirement alone describes every action's security policy.

The dependency list includes `wiresheet-wb`, `pxEditor-wb`, `backup-rt/wb`, `schedule-rt/wb`, `smartTableHx-wb`, `queryTable-wb`, `tagdictionary-rt`, `search-rt`, `driver-wb`, `workbench-wb`, `bajaui-wb`, `bajaux-ux` and shared chart/history/alarm/control modules. These are integration surfaces available to the module, not proof that every dependency contributes a visible command or embedded editor to the Modbus managers.

**AVIC Workbench mapping:** retain one shared HTML5 shell and canonical Station → Network → Driver → Device → Points tree. When a Client point container is selected, route to the Client Point Manager; for a Server point container, route to the Server Point Manager. Reuse the shared Point Manager where the model calls for common point operations. Render `FlexAddress` through a typed Property Sheet field editor, with explicit format validation supplied by Rust Modbus Core. Keep common navigation, tables, Inspector, dialogs, selection and command authorization in shared Workbench components; do not create separate shells for Modbus Client and Server. The AVIC functional managers, address editor and backend commands are not yet confirmed as implemented; this section records Niagara's declared UI contract.

## Niagara `modbusAsync-rt` → AVIC Modbus Async Driver Profile

The descriptor declares exactly three driver model types: `ModbusAsyncNetwork`, `ModbusAsyncDevice` and `ModbusAsyncDeviceFolder`. Its dependencies include `modbusCore-rt`, `serial-rt` and `basicDriver-rt`, in addition to the shared driver, history, schedule, control, query and platform services. This confirms a separate Modbus async network/device family built around the common Modbus Core. It does **not** disclose whether this profile means a specific serial mode, TCP transport, asynchronous scheduling strategy or another transport arrangement. The name alone is not enough to classify it as Modbus TCP or Modbus RTU.

AVIC should represent this as a distinct Modbus driver profile under the canonical `Station → Networks → Network → Driver → Device → Point` tree, sharing the Rust Modbus Core rather than creating a second protocol model. Keep the profile separate from already verified Modbus TCP and Modbus RTU until `modbusCore-rt` and `modbusAsync-wb` clarify the actual transport and configuration contract. Do not infer register maps, function codes, address offsets, polling/coalescing behavior, retries, timeouts, write semantics, discovery or device limits from this descriptor; obtain those from the corresponding runtime and Workbench descriptors and tests.

The Workbench descriptor declares exactly one manager type, `ModbusAsyncDeviceManager`. Its `agent` listens on both `modbusAsync:ModbusAsyncNetwork` and `modbusAsync:ModbusAsyncDeviceFolder`, with `requiredPermissions="r"`. This confirms a shared manager entry point for the network and device-folder objects and a declared read-permission requirement for the agent. It does not reveal the manager's commands, whether/how it creates devices, its write permissions, table columns, discovery workflow, context menu or property editors. Do not infer those behaviors from the manager name.

Its dependencies expose integration surfaces: `modbusCore-rt`/`modbusCore-wb`, `serial-rt`, `driver-wb`, `backup-rt`/`backup-wb`, `wiresheet-wb`, `pxEditor-wb`, `schedule-rt`/`schedule-wb`, `smartTableHx-wb`, `queryTable-wb`, `template-rt`/`template-wb`, `tagdictionary-rt`, `search-rt`, plus shared Workbench/Bajaui/Bajaux/GX and query components. This is dependency evidence only: it does not mean the Modbus Async manager contains a wire sheet, PX editor, backup console, schedule editor or all table/query tools. AVIC should reuse shared services and editors where the object contract requires them, rather than duplicating them inside the driver.

The dependency on `basicDriver-rt` is a Niagara implementation detail. That module is explicitly deprecated and must not become an AVIC base class or runtime. Rust owns canonical network/device/point state, scheduling, validation and lifecycle; any protocol I/O remains in an isolated C worker supervised by Rust. If the verified transport uses a physical serial port, it must use the same Supervisor-owned exclusive lease as BACnet MS/TP and Modbus RTU; the worker must not independently open the port. The current AVIC catalog entry documents the contract only: a dedicated async adapter, its HTML5 configuration view and end-to-end tests are not yet confirmed.

## Niagara `batchJob-rt` → AVIC Batch Job Service

The descriptor declares `BatchJobService`, `BatchJob`, `BatchJobPrototype`, `JobStage`, `JobStep`, `JobStepDetails`, `ValueList` and `ThreadPoolJobQueue`, plus `IBatchJobSummary`, `IJobStepSummary`, `IJobQueryManager`, `IJobSummaryManager` and `IJobStepContainer`. Device/network execution is represented by `DeviceNetworkJob`, `NetworkJobStage`, `NetworkJobStep`, `DeviceJobStep`, `ForEachDeviceStage`, `DeviceStepDetails` and `NetworkStepDetails`, with corresponding summary interfaces. `NetworkBatchAgent` is attached to `driver:DeviceNetwork`, so the batch-job capability is directly associated with a driver network in the station model. `IPrivilegedDeviceJobStep` explicitly identifies a privileged device-step category; the descriptor does not define its authorization algorithm. The module declares `.bjl` and `.bjsl` job/step log file types, `BatchJobHistoryRecord`, `JobStepHistoryRecord`, device/network step history records and `HistoryJobSummaryManager`. Retention types include `RetentionPolicy`, `PermanentRetentionPolicy`, `KeepNExecutionsRetentionPolicy`, `KeepNPerDeviceRetentionPolicy`, `TimeSinceLastModified` and the `IRetainable`/retention-domain interfaces.

AVIC maps this to a Rust-owned Batch Job Service integrated into the shared Workbench and canonical Project/Station/Network/Device tree. Launching from a selected `DeviceNetwork` must bind the job to that exact network/device scope; preview the full target set before execution and never silently widen it to the whole station. The service should support typed job prototypes, explicit stages and steps, per-network/per-device execution, bounded worker queues, progress and result summaries, structured logs and History integration. Batch operations must never bypass the relevant driver command APIs or device-level safety rules. Treat `IPrivilegedDeviceJobStep` as a warning that some step classes need stronger authorization: Security Core must authorize the selected scope and each mutating/privileged operation; require explicit engineer confirmation for consequential operations and audit actor, target set, step, approval and outcome. Enforce bounded concurrency, per-device isolation, cancellation, idempotency where applicable, durable progress and safe restart/recovery. These are AVIC architecture requirements, not behaviors proven by the XML descriptor.

`KeepNExecutionsRetentionPolicy` and `KeepNPerDeviceRetentionPolicy` establish that job execution history needs configurable retention at both global execution and per-device levels; the generic `RetentionPolicy`, `PermanentRetentionPolicy`, `TimeSinceLastModified` and `IRetainable` types provide the broader retention vocabulary. AVIC should retain summaries and audit evidence separately from bulky transient logs, and must not delete records required by audit or safety policy. The XML does not establish the exact Niagara scheduling, retry, cancellation or persistence semantics, so those must be verified before claiming compatibility. The current catalog/menu entry records the integration contract only: Rust job storage/queue, execution engine, History adapter and HTML5 Batch Job Manager are not yet implemented.

The descriptor also explicitly declares the `IPrivilegedDeviceJobStep` interface. This is evidence of a distinct privileged-step category, but it does not disclose which operations implement it or the Niagara authorization/confirmation sequence. AVIC must therefore enforce its own explicit Security Core policy and confirmation boundary rather than infer Niagara's exact rules.

## Niagara `batchJob-wb` → AVIC Batch Jobs Workbench

The Workbench descriptor confirms the engineer-facing layer of `batchJob-rt`. It declares `BatchJobList` (job list), `PrototypeJobList` (prototype list), `JobStageBuilder` (stage construction), `DeviceNetworkJobView` (network-job view), `DeviceTree`, `DeviceList` and `DeviceJobList` (target-device navigation/selection), `JobStepDetailsView` and `DeviceStepDetailsView` (step details), plus `BatchJobLogFileView` and `BatchJobStepLogFileView` (job and step logs). Retention editors include `RetentionPolicyFE`, `PermanentRetentionPolicyFE`, `TimeSinceLastModifiedFE`, `KeepNExecutionsRetentionPolicyFE` and `KeepNPerDeviceRetentionPolicyFE`.

The Workbench XML binds its view/editor agents to concrete runtime types: `BatchJobLogFileView`→`BatchJobLogFile`, `BatchJobStepLogFileView`→`BatchJobStepLogFile`, `PrototypeJobList`→`BatchJobPrototype`, `JobStepDetailsView`→`JobStepDetails`, `DeviceNetworkJobView`→`DeviceNetworkJob` and `DeviceStepDetailsView`→`DeviceStepDetails`. The retention editors similarly target `RetentionPolicy`, `PermanentRetentionPolicy`, `TimeSinceLastModified`, `KeepNExecutionsRetentionPolicy` and `KeepNPerDeviceRetentionPolicy`. These `agent/on` declarations establish the object-to-view association, not the exact columns, commands, interaction sequence or validation rules. `BatchJobList`, `JobStageBuilder`, `DeviceTree`, `DeviceList`, `DeviceJobList` and `DeviceNodeEvent` are also declared, but this descriptor does not specify their internal event protocol or tree data contract.

AVIC should present these as one integrated Batch Jobs Workbench, not unrelated menu stubs: Queue/List, Prototype Library, Stage Builder, Network Job, shared Device Tree/Target Selection, Execution/Step Details, Job Log, Step Log and Retention Settings. The device tree must reuse the existing canonical Navigator selection and permission model. Prototype editing and stage building must create typed Rust job definitions; selecting targets must show the exact network/device scope before launch; execution views must distinguish queued/running/completed/failed/cancelled outcomes only when returned by the Rust service. Log viewers should consume authorized structured log records rather than expose station filesystem paths. Retention editors should configure validated Rust policies, with audit-protected records excluded from unsafe deletion.

The descriptor dependencies include `template-rt` and `tagdictionary-rt` (templates and semantic tags), `schedule-rt`, `history-rt` and `alarm-rt` (schedules/history/alarms), `bql-rt`, `neql-rt` and `query-rt` (query/filter surfaces), `search-rt`, `nsh-wb`, `pdf-wb`, `gx-rt`/`gx-wb` (graphics/export), `driver-rt` and `batchJob-rt` (network/device job model), plus `workbench-wb`, `bajaui-wb`, `bajaux-ux`, `bajaux-rt`, `webEditors-ux`, `wbutil-wb`, `platform-wb` and `platform-rt` (shared engineering shell/services). These declared dependencies indicate integration points; they do not prove every feature is embedded in the Batch Jobs screen. They do not prove every feature is embedded in the batch-job screen. AVIC should link to those shared Workbench services rather than duplicate their editors. Niagara Java/UX editors are not copied; AVIC uses HTML5/JavaScript views over Rust APIs.

Together `batchJob-rt` + `batchJob-wb` give us both the runtime contract and the confirmed Workbench screen inventory. The AVIC catalog and Tools command currently describe this contract only; the Rust job engine, persistence/queue, History integration and actual HTML5 views remain unimplemented.

## Niagara `search-wb` → AVIC SearchSideBar (HTML5)

The shared right dock now has Inspector and Search tabs. A Rust Tree Search response populates the SearchSideBar with the result name, object type, parent and stable `node_id`; the result count and empty/loading/error states are shown explicitly. Selecting a result activates the same Navigator row, so the existing selection pipeline opens its Property Sheet and updates Inspector. The Navigator remains the source of selection and object details; the sidebar does not fabricate objects or bypass Rust permissions.

This implementation uses the existing Project tree search endpoint and its current response shape only. It does not claim cross-domain SearchService providers, pagination, or a full station-wide search service. The browser only renders Rust-authorized result records. The Search menu now exposes working Next Result, Previous Result and Clear Search actions; navigation selects the same Navigator row, while clearing restores the Project tree and resets the docked result list.


## Дополнение: документационный профиль bacnetAlarmRouter-doc

Получен отдельный Niagara descriptor `bacnetAlarmRouter-doc` (Tridium Europe 4.7.1, runtimeProfile=`doc`): ноль собственных типов, единственная зависимость `baja`, без собственных директорий. Это документационный профиль того же модуля `bacnetAlarmRouter`, а не новый Runtime-компонент, отдельный Workbench или новая функция. Он присоединяется к уже описанному `bacnetAlarmRouter-rt`; отдельную карточку и реализацию не создавать. Существующая карточка `BACnet Alarm Router` и раздел Runtime остаются единственным местом описания этого модуля.

## Прямой доступ к каталогу модулей Workbench

Каталог всех зарегистрированных инженерных модулей теперь открывается не только через **Вид → Все модули AVIC SCADA** и сочетание `Ctrl+Shift+M`, но и отдельной кнопкой **Модули** на верхней панели. Кнопка использует то же событие открытия и ту же общую рабочую область; второй каталог или отдельная оболочка не создаются. Браузерная регрессия проверяет наличие всех 51 зарегистрированных карточек, включая Graphics / Mnemoschemes, Users / Roles и Licensing. Карточки отражают заявленный уровень интеграции и не превращают отсутствующие backend/UI операции в фиктивно готовые функции.


## Страницы конечного пользователя — Page Authoring & Presentation

В Workbench добавлена отдельная рабочая область **Вид → Редактор и публикация страниц**, доступная также отдельной кнопкой **Страницы / Pages** на верхней панели. Она отделяет инженерную среду от интерфейса оператора и показывает два связанных режима:

- **Редактор страниц** — структура Station pages, будущие SVG/HVAC widgets и Point Bindings.
- **Просмотр пользователя** — отдельная браузерная оболочка опубликованной страницы: обзор объекта, AHU-мнемосхема, аварии/события и тренды.

Текущий экран — UI-прототип с явно помеченными демонстрационными значениями. Он не подключён к реальному оборудованию и не выдаёт sample values за live Runtime. Команда Publish намеренно отключена до реализации и подключения Rust Publish/Deployment API.

### Целевой производственный контракт

1. Rust Station Model хранит версионируемые Page Definitions: идентификатор, маршрут, layout, widgets, SVG asset refs, typed point bindings, navigation, visibility и revision.
2. Rust Compiler/Validator проверяет ссылки на точки, типы/единицы, read/write capabilities, отсутствующие assets, права и совместимость Station Artifact.
3. Publish создаёт неизменяемый versioned Page Bundle внутри Station Artifact; Deployment Manager доставляет его на PC или контроллер.
4. Station Presentation Runtime обслуживает опубликованные страницы через same-origin HTTPS и авторизованные user sessions; Engineering Workbench для этого не требуется.
5. Browser renderer получает только опубликованный manifest и разрешённые данные через typed Presentation API. Он не подключается напрямую к BACnet/Modbus и не исполняет инженерную логику.
6. Point bindings читают Point/Signal Runtime; команды проходят отдельный Rust authorization + validation + command path с audit, interlocks и подтверждением опасных действий.
7. Alarms, Trends/History и Schedules используют общие Station Services и права пользователя; пользовательские страницы не дублируют эти подсистемы.
8. PC и JACE-class controller используют один Page Bundle и один runtime contract; ограничения ресурсов контроллера влияют на производительность, но не меняют модель страниц.

### Обязательные границы

- HTML5/JavaScript отвечает за рендеринг и пользовательское взаимодействие.
- Rust владеет Page Model, binding resolution, authorization, publish, artifact и runtime delivery.
- C workers выполняют только протокольный I/O; конечный браузер никогда не обращается к ним напрямую.
- Публикация не равна открытию инженерного редактора: пользовательский URL открывает только опубликованный runtime.
- Demo preview не является доказательством live bindings, авторизации, публикации или JACE parity.

### Текущее состояние

| Часть | Подтверждённое состояние |
|---|---|
| Workbench entry point | Добавлен в View menu |
| Page list / editor-vs-preview navigation | UI реализован как демонстрационный workspace |
| End-user browser shell | Демонстрационный экран создан |
| Live Point Bindings | Не подключены |
| Page Model persistence / versioning | Не подтверждены |
| Rust validation / compiler integration | Не подключены |
| Publish / deployment | Не подключены; кнопка отключена |
| End-user authentication / RBAC | Не подключены в этой рабочей области |
| PC / JACE runtime delivery | Не подтверждена |

Процент готовности Presentation Runtime не выставляется: production API, публикация, live bindings и пользовательская авторизация ещё не подтверждены.

Navigator icon mapping now recognizes Niagara Station service, graphics, schedule, history, alarm, user and role node kinds. This is presentation support only: the current Rust `TreeNodeKind`/`station_tree_api.rs` does not yet emit Services, Graphics, History, Alarms, Schedules or Users/Roles branches. Do not treat icon support as backend integration; typed Rust models, persistence, API projection, RBAC and tests must precede those branches.
