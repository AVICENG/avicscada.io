/* AVIC Workbench module launcher.
 * This is a real navigation surface, not a mock editor. Each module advertises
 * only the capability currently wired into this Workbench branch.
 */
const modules = [
  {group:"Инженерная основа",items:[
    ["Навигационное дерево","nav","Подключено","Чтение канонической Project / Station / Network / Driver / Device / Point topology через Rust Engineering API.","Открыть Nav"],
    ["Property Sheet","properties","Подключено","Просмотр выбранного объекта и его конфигурации; доступность зависит от типа объекта и прав.","Выбрать объект"],
    ["Inspector","inspector","Подключено","Контекстные сведения о выбранном объекте.","Панель справа"],
    ["Palette","palette","Каталог ожидает интеграции","Панель предусмотрена в оболочке. Компоненты появятся из Rust Component Registry; фиктивные блоки не отображаются.","Открыть Palette"],
    ["Query / Data Explorer","query","Контракт определён","Niagara query-rt описывает типизированный Query API: Extent, Projection, Predicate, Expression, Ordering, Grouping, Having, QueryEngine и CompiledQuery. В AVIC это должен быть Rust Query Engine над канонической моделью; реализация и UI ещё не подключены.","Открыть Query"],
    ["BQL / Query Language","bql","Контракт определён","Niagara bql-rt задаёт язык запросов BQL, а bql-ux — набор UI-редакторов Boolean/String/Integer/Numeric/BitString/AbsTime/Enum/Facets Filter, FilterEntry, FilterSet и DynamicTimeRange. В AVIC это единый BQL Query Builder с редакторами условий по типам полей, компиляцией в типизированный Rust Query AST/план query-rt; без произвольного SQL, доступа браузера к файлам/сокетам или выполнения пользовательского кода. Parser, resolver и рабочий редактор ещё не подключены.","Открыть BQL"],
    ["Query Table","query-table","Контракт определён","Niagara queryTable-wb задаёт таблицу результатов типизированного запроса: выбор источника и свойств, настройку колонок, конфигурацию и просмотр таблицы, добавление Query Table на страницу и пакетное редактирование. AVIC должен связать это с Rust Query Engine и API точек, истории и аварий; рабочая таблица ещё не подключена.","Открыть Query Table"],
    ["Smart Table Framework","smart-table","Контракт определён","Niagara smartTableHx-wb расширяет таблицы общими представлениями Smart/Collection Table, Field Sheet, фильтрами по типам, вкладками и экспортом CSV/PDF. В AVIC это общий Table Framework для Query, Points, Alarms, History и Navigator; живой data provider, field editing и export pipeline ещё не подключены.","Открыть Smart Table"],
    ["Raster Images","raster","Контракт определён","Niagara raster-wb задаёт просмотр PNG, GIF, JPEG и SVG, просмотр изображений из каталогов с миниатюрами, сетку изображений и объект Picture. В AVIC это должен быть безопасный HTML5 asset browser/editor с проверкой типов файлов, прав доступа и ограничением размера; полноценный редактор и библиотека изображений ещё не подключены.","Открыть изображения"],
    ["Search / Поиск","search","Частично подключено","Niagara search-rt задаёт SearchService и провайдеры; search-ux — Quick Search, SearchWidget и виджеты результатов; search-wb встраивает FxQuickSearch в профиль Workbench и SearchSideBar в оболочку. В AVIC Quick Search и Search Workspace используют Rust Tree Search API; SearchSideBar показывает результаты и синхронизируется с Navigator. Общий SearchService и провайдеры истории, тревог, файлов и графики ещё не подключены.","Открыть поиск"],
    ["System Database","system-db","Контракт определён","Niagara systemDb-rt задаёт SystemDbService/SystemDb, InactiveSystemDb, SystemDbPingMonitor, SystemDbDeleteJob, SystemDbUnresolvedVirtualHandler и схему sys: с системными ключами NIAGARA_SYSTEM_INDEX и SYSTEM_DB_MODIFY. AVIC: Rust System Database для системных записей, состояния базы и контролируемых lifecycle jobs; не второй источник истины вместо canonical engineering model. systemIndex-rt использует отдельный производный индекс. Хранилище, API и экран управления ещё не подключены.","Открыть System DB"],
    ["System Index Service","system-index","Контракт определён","Niagara systemIndex-rt задаёт SystemIndexService, SystemIndexer, LocalSystemIndexer, SystemIndexJob, SystemIndexSource, SystemIndexDescriptor и IIndexQueryProvider. В AVIC это перестраиваемый Rust-индекс canonical engineering model для Search Service и Query Engine; индекс не является самостоятельным источником истины. Indexer и query-provider ещё не подключены.","Открыть System Index"],
    ["System Monitor Service","system-monitor","Контракт определён","Niagara systemMonitor-rt задаёт SystemMonitorService, SysMonWorker и набор мониторов, включая HeapMemoryMonitor и SocketStateMonitor, а также CPU, системную память, RAM disk, platform и reboot trigger. systemMonitor-wb связывает мониторинг с Workbench и зависит от chart/history/alarm, platform/workbench/Hx, query/search и PDF-модулей; descriptor systemMonitor-wb не объявляет собственных типов и modulePart, поэтому отдельный Niagara editor по этому XML не подтверждён. В AVIC это единый Rust Station Health Monitor и встроенная HTML5 Workbench-страница: обзор состояния, метрики, графики, история, аварии и настройки. JVM-specific показатели заменяются доступными OS/Rust/C метриками. Сборщик, API, экран мониторинга и alarm/history adapters ещё не подключены.","Открыть System Monitor"],
    ["Tag Dictionary / Semantic Model","tag-dictionary","Контракт определён","Niagara tagdictionary-rt задаёт TagDictionaryService, TagDictionary/SmartTagDictionary, TagRule и TagRuleCondition, scoped tags, логические условия Always/Never/And/Or, фильтры по типу/предку/отношению, типизированные device/point/network relations, включая ChildPointRelation, и базовые Name/DisplayName/Type/Input/Output/Station/History tags. tagdictionary-wb подтверждает Workbench UI: TagDictionaryManager (agent с requiredPermissions=W для TagDictionaryService), SelectFromListDialog и SelectTagGroupDialog. В AVIC это Rust Tag Dictionary поверх canonical engineering model и HTML5-редактор управления словарём, выбора тегов и групп; запись защищается Security Core. Теги — метаданные/классификация, не замена канонических свойств и связей. AVIC Runtime API и HTML5-редактор ещё не подключены.","Открыть Tag Dictionary"],
    ["Templates / Application Templates","templates","Контракт определён","Niagara template-rt задаёт TemplateService, ApplicationService, TemplateConfig/Values/State/Info, ConfigBinding, PasswordBinding, TemplateChannel/RelationInfo, NTPL file abstractions, memory scheme, InstallApplicationTemplateJob и UpgradeApplicationTemplateJob. template-wb подтверждает полноценный Workbench набор: TemplateSideBarNavTree, TemplateManager, TemplateBogEditor, TemplateConfigEditor, TemplateRelationEditor, TemplateIOEditor, TemplatePxEditor, TemplateHistoryDialog, DuplicateTemplateInfo, TemplateOptions, TemplateDeployProgressDialog, TagTable/TemplateTagChooser и input/output/tag-group selection dialogs. Поддерживаются WbDeployableNtplFile, deployable .ntpl/.napl files и file context-menu agent; зависимости включают Wire Sheet, PX Editor и Backup. В AVIC это единая Rust Template Service + HTML5 Template Workbench: библиотека, дерево, редакторы структуры/конфигурации/отношений/I-O, интеграция FBD и Graphics, история, дублирование, теги и staged deployment. PasswordBinding — только secret reference в SecretStore. API, package format, installer и полноценный UI ещё не подключены.","Открыть Templates"],
    ["Serial Port Service","serial","Контракт определён","Niagara serial-rt задаёт ISerialService, ISerialPort и параметры последовательного канала. serial-wb добавляет FlowControlModeFE — редактор свойства SerialFlowControlMode в Workbench, а не отдельный менеджер портов. В AVIC это отображается в Property Sheet; допустимые режимы должны приходить из Rust Serial Service с учётом адаптера. Физическим портом владеет Rust Supervisor через эксклюзивный lease для BACnet MS/TP и Modbus RTU. Менеджер портов и API ещё не подключены.","Последовательные порты"],
    ["Batch Jobs / Массовые задания","batch-jobs","Контракт определён","Niagara batchJob-rt задаёт движок пакетных заданий, а batchJob-wb — инженерные представления: BatchJobList, PrototypeJobList, JobStageBuilder, DeviceNetworkJobView, DeviceTree/DeviceList/DeviceJobList, JobStepDetailsView, DeviceStepDetailsView, журналы задания и шага, а также редакторы retention policies. В AVIC это единый Batch Jobs Workbench с вкладками Очередь, Прототипы, Построитель этапов, Устройства, Выполнение, Журналы и Хранение. Дерево устройств должно работать с тем же Navigator и canonical model. Это подтверждённая карта Niagara UI, но AVIC HTML5 manager и Rust API ещё не подключены.","Открыть Batch Jobs"]
  ]},
  {group:"Станция и инженерные редакторы",items:[
    ["Networks & Drivers","network","Частично подключено","Driver Interface показывает реальные manifest, protocol, transport, devices и physical points. Discovery доступен для поддерживаемых конфигураций. Полный Driver Manager и редактирование конфигурации ещё не подключены.","Открыть Nav"],
    ["BACnet Utilities","bacnet-util","Контракт Runtime изучен","Niagara bacnetUtil-rt — вспомогательный модуль BACnet. Объявляет DeviceOverride, ServiceOverride, ApduSizeOverride, ServicesSupportedOverride, RpmOverride и SegmentationOverride для переопределения возможностей устройства/сервиса; PeriodicNumericPoint и PooledWorkerPoint; метрики ReceivedBytes, SentBytes, ReceivedMessages, SentMessages, AverageLatency и Tokens; ForwardingWiretap и ForwardedMessageSink для наблюдения/пересылки сообщений. В AVIC это диагностические и tuning-возможности внутри BACnet Device Inspector/Diagnostics, а не отдельный драйвер и не отдельная сеть. Значения override должны быть явно настроены, проверены и аудированы; метрики — read-only. XML не описывает алгоритмы, правила применения overrides, формат wiretap capture или экран Workbench. Реализация AVIC пока не подтверждена.","Открыть BACnet Utilities"],
    ["BACnet Core Driver","bacnet-core","Контракт Runtime изучен","Niagara bacnet-rt — базовое ядро BACnet, общее для профилей OWS и AWS. Дескриптор подтверждает сеть/устройства BacnetNetwork, BacnetDevice и BacnetDeviceFolder; BACnet/IP, Ethernet и MS/TP link layers, network/transport/client/server stack, router/network ports, BDT/FDT и foreign-device registration. Есть типизированные BACnet object/config/data types, аналоговые/бинарные/multistate объекты, proxy points и tuning policies; discovery jobs для устройств, точек, расписаний и Trend Logs; COV/poll workers и poll-order policies; History/Trend Log extensions, Alarm/Event processing, Schedule import/export, file read/write, time synchronization, Who-Has, device ID change, backup-related and server object create/delete types. Экспорт Niagara points/schedules/history/alarm classes описан отдельными BACnet descriptors. В AVIC это базовый BACnet protocol/runtime contract под общими Network → Driver → Device → Points; OWS и AWS остаются отдельными профилями поверх него. XML не раскрывает конкретные wire-level алгоритмы, BACnet revision/feature conformance, тайминги, retry или реальную реализацию AVIC. Реальные C workers, Rust BACnet stack/API, discovery, COV, object mapping и UI ещё не подтверждены этим каталогом.","Открыть BACnet Core"],
    ["BACnet OWS Driver","bacnet-ows","Контракт RT + UX + WB изучен","Niagara bacnetOws-rt — отдельный драйверный модуль BACnet OWS в семействе BACnet. Подтверждённые типы: BacnetOwsNetwork, BacnetOwsDeviceFolder, LocalBacnetOwsDevice; конфигурации GetESummConfig и GetEventInfoConfig; jobs GetEnrollmentSummaryJob и GetEventInformationJob; BacnetThreadPoolWorker. Назначение jobs по именам — получение Enrollment Summary и Event Information; точный протокол обмена, поля конфигураций, расписание, retry и результаты XML не раскрывает. Модуль объявляет связи с общими History, Schedule, Backup, Alarm, Query, Chart и BACnet/Serial/MS-TP runtime. В AVIC это отдельный BACnet driver adapter в общей Station → Network → Driver → Device → Points модели; enrollment/event запросы — типизированные jobs через Rust Station Runtime и C worker, если подтвердится необходимость собственного транспорта. bacnetOws-ux подтверждает BacnetOwsDeviceUxManager на BacnetOwsNetwork и BacnetOwsDeviceFolder, а также BacnetOwsJsBuild. Значит, OWS имеет контекстный UX-менеджер для сети и папки устройств; Workbench-модуль bacnetOws-wb добавляет BacnetOwsDeviceManager с requiredPermissions=W на тех же объектах. Следовательно, общая точка входа менеджера сети/папки подтверждена для UX и Workbench; точные экраны, операции и последовательность действий XML не раскрывает. Не смешивать его с BACnet AWS и не считать OWS тем же самым профилем.", "Открыть BACnet OWS"],
    ["BACnet AWS Driver","bacnet-aws","Контракт Runtime определён","Niagara bacnetAws-rt — специализированное расширение BACnet Runtime: BacnetAwsNetwork/Device, LocalBacnetAwsDevice, BACnet object configuration (AccessDoor, Accumulator, Command, EventLog, LoadControl, PulseConverter, StructuredView), Backup/Restore, Communication Control, Reinitialize, Create/Delete Object, Trend Log discovery и Event Log import. В AVIC это отдельный профиль/адаптер BACnet поверх общего BACnet driver stack, не новый независимый протокол. Backup/Restore и device/object commands требуют preview, строгой авторизации, подтверждения, аудита и проверки совместимости. bacnetAws-ux подтверждает Bajaux manager BacnetAwsDeviceUxManager на BacnetAwsNetwork и BacnetAwsDeviceFolder. bacnetAws-wb добавляет три Workbench agents с requiredPermissions=W: BacnetAwsConfigManager на BacnetAwsConfigDeviceExt/BacnetAwsConfigFolder, BacnetAwsHistoryImportManager на BacnetAwsHistoryDeviceExt и BacnetAwsDeviceManager на BacnetAwsNetwork/BacnetAwsDeviceFolder. Это подтверждает отдельные контексты управления конфигурацией, импорта истории и управления устройствами; конкретные поля/кнопки XML не раскрывает. Runtime jobs и UI managers ещё не реализованы в AVIC. Дополнительный web-app descriptor подтверждает BacnetAwsServlet на /bacnetAws/* для backup download с multipart limits (10 MiB memory threshold, 100 MiB per file, 200 MiB per request) и CSRF filter для GET/POST; AVIC пока не имеет такого endpoint.","Открыть BACnet AWS"],
    ["BACnet Migration","bacnet-migrator","Контракт Workbench изучен","Niagara bacnetMigrator-wb — инструмент преобразования конфигураций BACnet Web Service (WS) в BACnet AWS и преобразования BACnet Link Layer, а также миграции Trend Log Alarm Source extension. Подтверждены три converter-типа: BacnetWsToAwsConverter, BacnetLinkLayerConverter и BacnetTrendLogAlarmSourceExtConverter. Это migration/conversion toolchain, а не самостоятельный BACnet driver и не runtime network. В AVIC это отдельный мастер миграции: анализ исходной конфигурации, preview изменений, отчёт совместимости, преобразование в staging-модель, валидация и только затем подтверждённое применение к целевой BACnet AWS модели. XML не раскрывает алгоритмы, поддерживаемые версии/поля, обратимость, loss mapping или порядок выполнения; не обещать автоматическую конверсию без дополнительной спецификации и тестовых fixtures.", "Открыть BACnet Migration"],
    ["CCN Driver","ccn","Контракт Runtime определён","Niagara ccn-rt + ccn-wb описывают CCN Network/Device, Controller/Point/Table/Bridge/Alarm History модели, typed enums, writable/read proxy points, FID/PIC/Data Table объекты и Learn/Add jobs, а также специализированные Workbench managers: CcnNetworkView, CcnDeviceManager, CcnDataPointsListManager, CcnFidPointListManager, CcnTableManager, CcnDataTableManager, CcnAlarmHistoryManager и CcnTimeScheduleManager. В AVIC это отдельный legacy/proprietary driver adapter под общим Network/Driver/Device/Point деревом, с CCN-специализированными представлениями поверх общей Workbench. Это не BACnet/Modbus и не доказательство наличия AVIC C worker. Для реального подключения нужны protocol specification/licensing, C worker implementation, transport/serial ownership, typed point mapping, discovery jobs и tests.","Открыть CCN"],
    ["Points / Runtime","points","Чтение подключено","Physical Points отображаются в Driver Property Sheet; Station Runtime snapshot доступен отдельным read-only запросом.","Открыть Station"],
    ["FBD / Wire Sheet","fbd","Частично подключено","HTML5 Wire Sheet подключён к выбору Point из Navigator и показывает локальные ссылки на точки. Каталог блоков, проверка портов, компиляция и сохранение ожидают Rust FBD API.","Открыть Wire Sheet"],
    ["Program Editor","program","Ожидает Program UI/API","Niagara program-wb задаёт Program Editor, Field Sheet, Recompile, Robot Editor, Module Builder, Batch Editor и подпись кода. В AVIC эти инструменты должны работать через Rust ProgramService; интерфейс ещё не подключён.","Program module"],
    ["Graphics / Mnemoschemes","graphics","Редактор ожидает интеграции","Редактор мнемосхем, SVG-библиотека HVAC и point bindings должны работать поверх канонической модели и Rust API.","Контракт Rust → UI"],
    ["Trends / History","history","Ожидает History UI/API","Вкладка и графики должны подключаться к History API; готового экрана здесь пока нет.","History module"],
    ["Schedules","schedules","Ожидает Schedule UI/API","Редактор календарей и расписаний ещё не подключён.","Schedule module"],
    ["Alarms / Events","alarms","Ожидает Alarm UI/API","Нужны список активных аварий, подтверждение, фильтры и история событий.","Alarm module"]
  ]},
  {group:"Эксплуатация и администрирование",items:[
    ["BOX Analyzer / Session Diagnostics","box-analyzer","Контракт UI подтверждён","Niagara boxAnalyzer-rt объявляет BoxAnalyzer и BoxFrameRecord; boxAnalyzer-wb подтверждает BoxAnalyzerView (agent на BoxAnalyzer) и BoxAnalyzerViewExporter (agent на BoxAnalyzerView). AVIC: read-only диагностика BOX session/channel с фильтрацией записей, просмотром временной последовательности и экспортом разрешённого диагностического представления через Rust Host. Реальные frame fields, capture controls, retention и exporter format XML не раскрывает; AVIC capture/parser/store/API и экран ещё не подключены. Секреты и payload по умолчанию скрыты.","BOX Analyzer"],
    ["Users / Roles","security","Ожидает интеграции","Нужны Security Core, login/session lifecycle и RBAC. Niagara box-rt служит референсом серверного session/channel gateway, а boxAnalyzer-rt — диагностикой BOX frame/channel обмена. В AVIC диагностика должна быть read-only, с маскированием секретов и без прямых сокетов/доступа к файловой системе из браузера. Полный session manager и интерактивный User Manager ещё не подключены.","Security module"],
    ["Licensing","licensing","Ожидает Licensing UI/API","Host-ID, подписанная offline-лицензия, лимиты точек и экран управления лицензией ещё не подключены к Workbench.","Licensing module"],
    ["Deployment","deployment","Ожидает Deployment UI/API","Сборка Station Artifact, проверка Generation, доставка и активация на PC / controller должны управляться Rust.","Deployment module"],
    ["AI Assistant","ai","Архитектурная точка интеграции","AI entry points проектируются через Rust AI Gateway; любые изменения конфигурации требуют подтверждения инженера.","AI Gateway"]
  ]}
];
const englishDescriptions = {
  "nav": "Reads canonical Project / Station / Network / Driver / Device / Point topology through the Rust Engineering API.",
  "properties": "Displays the selected object's properties and configuration, subject to object type and permissions.",
  "inspector": "Contextual information about the selected object.",
  "palette": "The dock is present. Components will be supplied by the Rust Component Registry; no placeholder blocks are fabricated.",
  "query": "Niagara query-rt defines a typed query model: extents, projections, predicates, expressions, ordering, grouping, HAVING and compiled queries. AVIC will implement this in the Rust Query Engine over the canonical model; the engine and UI are not connected yet.",
  "bql": "Niagara bql-rt defines the BQL language/runtime, while bql-ux declares UI editors for Boolean/String/Integer/Numeric/BitString/AbsTime/Enum/Facets filters, FilterEntry, FilterSet and DynamicTimeRange. AVIC maps these to one BQL Query Builder with field-type-aware condition editors, compiling into the typed Rust query-rt AST/plan. No arbitrary SQL, browser filesystem/socket access or user-code execution. The parser, resolver and working editor are not connected yet.",
  "query-table": "Niagara queryTable-wb defines a query-result table with source and property selection, configurable columns, saved configuration, result viewing, page insertion and batch editing. AVIC will connect it to the Rust Query Engine; the working table and API are not connected yet.",
  "query-table": "Niagara queryTable-wb defines a query-result table: source and property selection, configurable columns, table configuration and viewing, adding a Query Table to a page, and batch field editing. AVIC must connect it to the Rust Query Engine and canonical points, history and alarm APIs; the working table is not connected yet.",
  "raster": "Niagara raster-wb defines PNG, GIF, JPEG and SVG viewing, directory thumbnails, picture grids and Picture objects. AVIC maps this to a secure HTML5 asset browser/editor with file-type validation, access checks and size limits; the full editor and image library are not connected yet.",
  "search": "Niagara search-rt defines SearchService and providers; search-ux defines Quick Search, SearchWidget and results widgets; search-wb embeds FxQuickSearch in the Workbench profile and SearchSideBar in the shell. AVIC Quick Search and Search Workspace use the Rust Tree Search API; SearchSideBar displays results and synchronizes selection with Navigator. The unified SearchService and history, alarm, file and graphics providers remain pending.",
  "system-monitor": "Niagara systemMonitor-rt defines SystemMonitorService, SysMonWorker, HeapMemoryMonitor, SocketStateMonitor, CPU and memory monitors, RAM disk, platform and reboot-time triggers. systemMonitor-wb integrates with chart/history/alarm, platform/workbench/Hx, query/search and PDF modules but declares no dedicated editor type. AVIC maps this to a Rust Station Health Monitor and integrated HTML5 Workbench page. JVM-specific metrics are replaced by OS, Rust Runtime and C worker metrics. Collector, API, page and adapters are not connected yet.",
  "batch-jobs": "Niagara batchJob-rt defines the execution service; batchJob-wb adds BatchJobList, PrototypeJobList, JobStageBuilder, DeviceNetworkJobView, DeviceTree/DeviceList/DeviceJobList, step-detail views, job/step log viewers and retention-policy editors. AVIC maps these to one integrated Batch Jobs Workbench with Queue, Prototypes, Stage Builder, Devices, Execution, Logs and Retention views, sharing the canonical Navigator device tree. This is a verified Niagara UI capability map, not an implemented AVIC screen; the HTML5 manager and Rust API are not connected yet.",
  "bacnet-util": "Niagara bacnetUtil-rt is a BACnet utility/runtime support module, not a separate driver. It declares device/service capability overrides (APDU size, supported services, RPM and segmentation); PeriodicNumericPoint and PooledWorkerPoint; communication metrics for received/sent bytes and messages, average latency and MS/TP tokens; and ForwardingWiretap/ForwardedMessageSink message observation/forwarding types. AVIC maps these as diagnostics and carefully authorized tuning controls within the shared BACnet Device Inspector, not as a new network or driver. Metrics remain read-only; overrides require explicit configuration, validation and audit. The descriptor does not reveal override algorithms, wiretap capture format, Workbench screens or an implemented AVIC service/UI.",
  "bacnet-core": "Niagara bacnet-rt is the shared BACnet runtime foundation for BACnet OWS and AWS profiles. It declares BACnet network/device/folder types; IP, Ethernet and MS/TP link layers; network, transport, client and server stack layers; router/network-port and BDT/FDT/foreign-device types; typed BACnet data, object and configuration models; analog, binary and multistate objects; proxy points and tuning policies; device/point/schedule/Trend Log discovery jobs; COV and polling workers/policies; History/Trend Log extensions; Alarm/Event processing; Schedule import/export; file transfer, time synchronization, Who-Has and device-ID-change jobs; BACnet server object creators/deletors; and export descriptors for Niagara points, schedules, histories and alarm classes. AVIC maps this as the shared BACnet protocol/runtime contract under the common Network → Driver → Device → Points model, with OWS and AWS kept as separate profiles. The descriptor does not establish wire-level algorithms, BACnet revision conformance, timing/retry behavior or an implemented AVIC stack, worker, API, discovery/COV service or UI.",
  "serial": "Niagara serial-rt defines the serial service and channel parameters. serial-wb adds FlowControlModeFE, a Workbench property editor for SerialFlowControlMode—not a standalone port manager. AVIC maps this to the Property Sheet; allowed modes must come from the Rust Serial Service and the selected adapter capabilities. The Rust Supervisor retains exclusive physical-port lease ownership for BACnet MS/TP and Modbus RTU. The port manager and API are not connected yet.",
  "ccn": "Niagara ccn-rt + ccn-wb define CCN network/device, controller/point/table/bridge/alarm-history models, typed enums, writable/read proxy points, FID/PIC/Data Table objects and Learn/Add jobs, plus dedicated Workbench managers: CcnNetworkView, CcnDeviceManager, CcnDataPointsListManager, CcnFidPointListManager, CcnTableManager, CcnDataTableManager, CcnAlarmHistoryManager and CcnTimeScheduleManager. AVIC maps these to CCN-specific views within the shared Workbench and a separate legacy/proprietary driver adapter—not BACnet/Modbus and not evidence of an AVIC C worker. Real integration still requires protocol specification/licensing, a C worker, transport ownership, typed point mapping, discovery jobs and tests.",
  "bacnet-aws": "Niagara bacnetAws-rt is a specialized extension of the BACnet runtime: BacnetAwsNetwork/Device, LocalBacnetAwsDevice, BACnet object configuration (AccessDoor, Accumulator, Command, EventLog, LoadControl, PulseConverter, StructuredView), Backup/Restore, Communication Control, Reinitialize, Create/Delete Object, Trend Log discovery and Event Log import. AVIC maps it as a BACnet-specific profile/adapter on the shared BACnet driver stack, not a separate protocol. Backup/Restore and device/object commands require preview, strict authorization, explicit confirmation, audit and compatibility checks. Companion WB/UX XML was not supplied, so dedicated editors are unknown; these runtime jobs are not implemented in AVIC yet.",
  "network": "Driver Interface displays real manifests, protocol, transport, devices and physical points. Discovery is available for supported configurations. Full Driver Manager and configuration editing are not connected.",
  "points": "Physical Points are shown in Driver Property Sheet; Station Runtime snapshots are available through a separate read-only request.",
  "fbd": "The HTML5 Wire Sheet is connected to Navigator point selection and displays local point references. The component registry, port validation, compilation and persistence still require the Rust FBD API.",
  "program": "Niagara program-wb defines Program Editor, Field Sheet, Recompile, Robot Editor, Module Builder, Batch Editor and code signing. AVIC will provide these tools through the Rust ProgramService; the UI is not connected yet.",
  "graphics": "The graphics editor, HVAC SVG library and point bindings must use the canonical model and Rust API.",
  "history": "Trend charts and History views must connect to the History API; the finished screen is not available yet.",
  "schedules": "Calendar and schedule editing is not connected yet.",
  "alarms": "The alarm console needs active alarms, acknowledgement, filtering and event history.",
  "box-analyzer": "Niagara boxAnalyzer-rt declares BoxAnalyzer and BoxFrameRecord; boxAnalyzer-wb confirms BoxAnalyzerView (agent on BoxAnalyzer) and BoxAnalyzerViewExporter (agent on BoxAnalyzerView). AVIC maps this to read-only BOX session/channel diagnostics with filtered frame records, a time-ordered view and export of an authorized diagnostic representation through Rust Host. The XML does not reveal exact frame fields, capture controls, retention or exporter format; AVIC capture/parser/store/API and screen are not connected yet. Secrets and payloads are hidden by default.",
  "security": "AVIC needs Security Core, login/session lifecycle and RBAC. Niagara box-rt is the reference for a server-owned session/channel gateway; boxAnalyzer-rt adds BOX frame/channel diagnostics. AVIC diagnostics must be read-only, redact secrets and never grant browser socket or filesystem access. The complete session manager and interactive User Manager are not connected yet.",
  "licensing": "Host-ID, signed offline licensing, point limits and the License Manager screen are not connected to Workbench yet.",
  "deployment": "Station Artifact build, Generation verification, delivery and activation on PC / controller must be coordinated by Rust.",
  "ai": "AI entry points are designed through the Rust AI Gateway; an engineer must approve configuration changes."
};
const $=id=>document.getElementById(id);
const isRu=()=>document.documentElement.lang!=="en";
function statusClass(status){return status==="Подключено"||status==="Чтение подключено"?"ready":status==="Частично подключено"?"partial":"pending";}
function openModules(){
 const host=$("detail-content");if(!host)return;
 document.dispatchEvent(new CustomEvent("avic:activate-workspace-view"));
 $("detail-title").textContent=isRu()?"Модули AVIC SCADA":"AVIC SCADA Modules";
 $("detail-subtitle").textContent=isRu()?"Единая рабочая среда · состояние интеграции":"Unified Workbench · integration status";
 const refresh=$("refresh-runtime");if(refresh)refresh.disabled=true;
 host.replaceChildren();
 const intro=document.createElement("section");intro.className="module-overview";
 const lead=document.createElement("div");lead.className="module-overview-lead";
 const h=document.createElement("h2");h.textContent=isRu()?"Инженерная среда AVIC":"AVIC Engineering Environment";
 const p=document.createElement("p");p.textContent=isRu()?"Модули собираются в одном Workbench. Статус означает фактическую связь с текущей оболочкой, а не обещание готовности всей подсистемы.":"Modules share one Workbench. Status describes actual wiring to this shell, not a claim that the entire subsystem is complete.";
 lead.append(h,p);intro.append(lead);
 const counts=modules.flatMap(g=>g.items).reduce((a,m)=>{const c=statusClass(m[2]);a[c]++;return a;},{ready:0,partial:0,pending:0});
 const summary=document.createElement("div");summary.className="module-summary";
 for(const [key,label] of [["ready",isRu()?"Подключено":"Connected"],["partial",isRu()?"Частично":"Partial"],["pending",isRu()?"В работе":"Pending"]]){
  const item=document.createElement("div");item.className="module-summary-item";
  const value=document.createElement("strong");value.textContent=String(counts[key]);
  const caption=document.createElement("span");caption.textContent=label;item.append(value,caption);summary.append(item);
 }
 intro.append(summary);host.append(intro);
 for(const group of modules){
  const section=document.createElement("section");section.className="module-section";
  const title=document.createElement("h3");title.textContent=isRu()?group.group:({
   "Инженерная основа":"Engineering Foundation",
   "Станция и инженерные редакторы":"Station & Engineering Editors",
   "Эксплуатация и администрирование":"Operations & Administration"
  }[group.group]||group.group);section.append(title);
  const grid=document.createElement("div");grid.className="module-grid";
  for(const [name,id,status,description,action] of group.items){
   const card=document.createElement("article");card.className="module-card";
   const top=document.createElement("div");top.className="module-card-top";
   const heading=document.createElement("h4");heading.textContent=name;
   const badge=document.createElement("span");badge.className="module-status "+statusClass(status);badge.textContent=isRu()?status:({
    "Подключено":"Connected","Чтение подключено":"Read connected","Частично подключено":"Partially connected",
    "Каталог ожидает интеграции":"Registry integration pending","Редактор ожидает интеграции":"Editor integration pending","Частично подключено":"Partially connected",
    "Ожидает History UI/API":"History UI/API pending","Ожидает Schedule UI/API":"Schedule UI/API pending",
    "Ожидает Alarm UI/API":"Alarm UI/API pending","Ожидает интеграции":"Integration pending",
    "Ожидает Licensing UI/API":"Licensing UI/API pending","Ожидает Deployment UI/API":"Deployment UI/API pending","Ожидает Program UI/API":"Program UI/API pending",
    "Архитектурная точка интеграции":"Integration entry point"
   }[status]||status);top.append(heading,badge);
   const body=document.createElement("p");body.textContent=isRu()?description:(englishDescriptions[id]||description);
   const footer=document.createElement("div");footer.className="module-card-footer";
   const code=document.createElement("code");code.textContent=id.toUpperCase();
   const button=document.createElement("button");button.type="button";button.className="module-open";
   button.textContent=isRu()?action:({
    "Открыть Nav":"Open Nav","Выбрать объект":"Select object","Панель справа":"Right dock","Открыть Palette":"Open Palette",
    "Открыть Query":"Open Query",
    "Открыть Query Table":"Open Query Table",
    "Открыть изображения":"Open Images",
    "Открыть поиск":"Open Search",
    "Открыть Station":"Open Station","Контракт Rust → UI":"Rust → UI contract","Открыть Wire Sheet":"Open Wire Sheet","History module":"History module",
    "Schedule module":"Schedule module","Alarm module":"Alarm module","Security module":"Security module",
    "Licensing module":"Licensing module","Deployment module":"Deployment module","Program module":"Program module","AI Gateway":"AI Gateway"
   }[action]||action);
   button.addEventListener("click",()=>{
    if(id==="nav"||id==="network"||id==="points")document.querySelector('.dock-tab[data-dock="nav"]')?.click();
    else if(id==="properties"){
     const selected=document.querySelector("#tree-root .tree-row.selected");
     if(selected)selected.click();
     else{
      document.querySelector('.dock-tab[data-dock="nav"]')?.click();
      const status=document.getElementById("status-message");
      if(status)status.textContent=isRu()?"Выберите объект в Nav для открытия Property Sheet.":"Select an object in Nav to open its Property Sheet.";
     }
    }
    else if(id==="palette")document.querySelector('.dock-tab[data-dock="palette"]')?.click();
    else if(id==="inspector")document.querySelector(".inspector-dock")?.scrollIntoView({block:"nearest"});
    else if(id==="search"){
     const input=document.getElementById("quick-search");
     input?.focus();
     const status=document.getElementById("status-message");
     if(status)status.textContent=isRu()?"Quick Search: поиск по объектам дерева. Межмодульные провайдеры SearchService ещё подключаются.":"Quick Search: Navigator tree search. Cross-module SearchService providers are still pending.";
    }
    else if(id==="fbd"){
     document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{
      id:"module-fbd",label:name,title:name,
      subtitle:isRu()?"Редактор логики Station":"Station logic editor",
      category:"FBD / Scheduler",kind:"fbd-editor"
     }}));
    }
    else {
     document.dispatchEvent(new CustomEvent("avic:open-view",{detail:{
      id:"module-"+id,label:name,title:name,
      subtitle:isRu()?"Состояние интеграции модуля":"Module integration status",
      category:isRu()?group.group:({ "Инженерная основа":"Engineering Foundation","Станция и инженерные редакторы":"Station & Engineering Editors","Эксплуатация и администрирование":"Operations & Administration"}[group.group]||group.group),
      status:isRu()?status:badge.textContent,
      description:isRu()?description:(englishDescriptions[id]||description),
      kind:"module-status"
     }}));
    }
   });
   footer.append(code,button);card.append(top,body,footer);grid.append(card);
  }
  section.append(grid);host.append(section);
 }
 $("current-path").textContent=isRu()?"Модули":"Modules";
 document.dispatchEvent(new CustomEvent("avic:register-current-view",{detail:{
  id:"workspace-modules",label:isRu()?"Модули SCADA":"SCADA Modules",
  title:isRu()?"Модули AVIC SCADA":"AVIC SCADA Modules",
  subtitle:isRu()?"Единая рабочая среда · состояние интеграции":"Unified Workbench · integration status",
  kind:"module-catalog"
 }}));
}
document.addEventListener("avic:open-modules",openModules);
