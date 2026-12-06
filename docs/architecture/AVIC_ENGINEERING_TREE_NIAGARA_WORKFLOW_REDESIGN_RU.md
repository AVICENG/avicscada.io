# AVIC Engineering Tree — переработка по сценариям Niagara без миграции Python-дерева

**Статус:** архитектурное решение / проектирование  
**Связанные задачи:** #155, #156, #158, #161  
**Целевой стек:** Rust Engineering Core + HTML5/JavaScript Workbench + C protocol workers

## 1. Решение

Старое Python-дерево AVIC не переносится в Rust механически и не является спецификацией нового интерфейса. Оно используется только для инвентаризации существующих функций, данных, сценариев и потенциально полезных решений.

Новое дерево проектируется заново:
- Niagara Workbench — основной функциональный ориентир по инженерной навигации и взаимодействию.
- Каноническая модель AVIC — единственный источник истины по объектам, отношениям и идентичности.
- Rust — владелец модели, дерева, правил, прав, ревизий и команд изменения.
- HTML5/JavaScript — клиент отображения и взаимодействия, без параллельной модели.
- C Workers — только протокольный ввод/вывод, не владеют деревом или проектом.

Перенимается функциональный опыт, но не копируются проприетарные форматы Niagara, Baja, ORD или Px и их внутренняя реализация.

## 2. Что изучаем в Niagara

Документация Niagara Workbench описывает важные инженерные принципы:
- Nav tree служит для навигации по компонентам; один объект может открываться в разных Views в общей View Pane.
- Для объекта могут быть доступны Wire Sheet, Property Sheet и Px View; представление выбирается по типу объекта и контексту.
- Контекстное меню предлагает доступные Views и Actions.
- Рабочая область поддерживает вкладки.
- Nav sidebar и Palette sidebar решают разные задачи: навигация по существующим объектам и выбор компонентов для добавления.
- Px Editor использует отдельные панели свойств и дерева виджетов, а графические элементы связываются с объектами/значениями.
- Drag-and-drop применяется между деревом, редакторами и рабочей областью; допустимое действие зависит от типа источника и цели.

Источники функциональной сверки:
- Niagara 4 User Guide, разделы About Views, About Workbench, Nav sidebar, View pane, popup menus и component editing: https://downloads.onesight.solutions/Tridium/Niagara%204%20Documentation/docUser/docUser.pdf
- Tridium Niagara Engineering Tips and Tricks: https://www.tridium.com/content/dam/tridium/en/documents/events/ns24/PW2-EngineeringTipsAndTricks.pdf
- Niagara 4 Graphics Guide: https://downloads.innon.com/hubfs/downloads.innon.com/Tridium%20Niagara/Niagara4/Documents/Tridium_Niagara_4_Graphics_Guide_Documents.pdf

Эти материалы нужны для анализа рабочих сценариев, а не для копирования точных панелей, названий или объектной модели Niagara.

## 3. Принципы AVIC Tree

1. **Canonical-first.** В дереве существуют только объекты канонической модели или явно помеченные результаты discovery. Нельзя создавать фиктивные Device, Point, Network или ProtocolChannel ради красивой иерархии.
2. **Identity != display name.** Команды и связи используют стабильные ID. Имя, путь, индекс строки и положение в UI не являются идентификаторами.
3. **One object, multiple views.** Один объект может иметь несколько редакторских представлений в общей рабочей области. Открытие Inspector, FBD или Graphics не создаёт копию объекта.
4. **Tree != runtime monitor.** Конфигурация хранится отдельно от runtime overlay. Значение, timestamp, quality, freshness, connection, alarm и diagnostics поступают отдельно.
5. **No synthetic persistence.** Виртуальные группы и фильтры могут быть UI-представлениями, но не должны выглядеть как реальные конфигурационные сущности.
6. **Typed actions.** Контекстные действия и drag/drop — типизированные команды Rust Core. Capabilities в ответе дерева — подсказки UI, не механизм авторизации.
7. **Safe by default.** Несовместимый drop, устаревшая ревизия, отсутствие прав или неподтверждённая идентичность приводят к отказу.
8. **Scale.** Lazy loading, bounded pagination, поиск и стабильные cursors обязательны для больших проектов.
9. **Cross-platform.** Одна модель/API для Windows SCADA host и Linux/JACE-like target.
10. **AI uses same contract.** ИИ использует те же typed Engineering API, валидаторы и права, что и инженер.

## 4. Предлагаемая иерархия AVIC

Это логическая модель навигации, а не требование создавать пустые папки. Узел отображается только при наличии канонической сущности, контейнера или явно обозначенного UI-представления.

    AVIC
    └── Projects
        └── <Project>
            ├── SCADA Applications
            │   └── <SCADA Application>
            │       └── Station
            │           ├── Networks
            │           │   └── <Physical Network>
            │           │       └── <Driver Instance>
            │           │           └── <Device>
            │           │               └── Points
            │           ├── Devices              [optional cross-view]
            │           ├── Points               [optional catalog/filter]
            │           ├── Folders / Equipment   [engineer-defined]
            │           ├── FBD
            │           │   ├── Pages
            │           │   ├── Blocks
            │           │   └── Connections
            │           ├── Graphics
            │           │   ├── Pages
            │           │   ├── Templates
            │           │   ├── Symbols
            │           │   └── Assets
            │           └── Services
            │               ├── Alarms
            │               ├── History
            │               ├── Schedules
            │               ├── Notifications
            │               └── Time
            ├── Controller Applications
            │   └── <Controller Application>
            │       └── Target / Station Runtime
            │           ├── Networks
            │           ├── Devices
            │           ├── Points
            │           ├── FBD
            │           └── Runtime Services
            └── Security
                ├── Users
                ├── Roles
                └── Permissions

### Оговорки к иерархии
- Networks — реальные настроенные сетевые объекты. Устройство без подтверждённой сети не должно автоматически попадать в фиктивную сеть unassigned. Оно отображается как явно не назначенное и требует разрешения/валидации.
- Driver Catalog (доступные типы драйверов) и Driver Instance (настроенный экземпляр) — разные понятия. Каталог не является частью топологии развёрнутых устройств.
- Результаты discovery сначала показываются в отдельном preview/inbox с source, timestamp, confidence и evidence. Только принятие инженером создаёт канонические сущности.
- Devices и Points на уровне Station могут быть представлениями/фильтрами на те же ID, а не дублирующими объектами.
- FBD Pages — представления единого station-wide графа, а не независимые программы или копии блоков.
- Graphics — инженерные страницы мнемосхем. Generic Web Application и website routes не смешиваются с процессными Graphics.
- Security имеет определённую область действия (Project или Station) и не дублируется в ветках без причины.

## 5. Niagara workflow → AVIC workflow

| Инженерная задача | Урок из Niagara | Реализация AVIC |
|---|---|---|
| Найти объект | Nav tree, поиск, locator/path | Rust Tree API: children, search, breadcrumbs, stable IDs |
| Открыть объект | Default view / выбор Views | Общая Workspace с типизированными вкладками |
| Посмотреть свойства | Property Sheet | Inspector: свойства, связи, revision, права, диагностика |
| Редактировать логику | Wire Sheet | Отдельный FBD Editor над каноническим Station graph |
| Редактировать мнемосхему | Px View / Px Editor | HTML5 Graphics Editor; Rust model → validated artifact |
| Добавить компонент | Palette + drag/drop | Типизированный Block/Symbol/Service Catalog + validation preview |
| Контекстные операции | Right-click popup actions | Actions manifest + Rust authorization/validation |
| Несколько объектов | Multi-select, tabs, views | Multi-select с явной семантикой; вкладки одной Workspace |
| Навигация по сети | Station/network component tree | Canonical Network → Driver Instance → Device → Point |
| Live status | Component/point status views | Отдельный runtime overlay |

## 6. Общая рабочая область

Workbench сохраняет единый инженерный контекст:
- верхнее меню и поиск/командная строка;
- слева — сворачиваемая панель дерева; в свёрнутом состоянии остаётся компактная полоса значков;
- по центру — общая tabbed workspace для FBD, Graphics, свойств, сетевых настроек и сервисов;
- справа или снизу — Inspector/Properties, связи, runtime quality и диагностика;
- Palette/Library — отдельная панель доступных блоков, символов, шаблонов и ресурсов, не смешанная с деревом существующих объектов.

Двойное нажатие открывает default view объекта. Контекстное меню предлагает только допустимые действия и представления. Не создавать отдельное приложение/страницу на каждый раздел дерева без необходимости.

## 7. Контракт Tree API

Tree API принадлежит Rust Engineering Core. Минимальный узел:
- node_id: стабильный канонический ID или namespaced ID виртуального представления;
- parent_id;
- kind: закрытый enum типов узлов;
- display_name;
- has_children и bounded pagination cursor;
- object_revision и project_revision;
- capabilities: UI hints, не замена серверной авторизации;
- config_state: configured / draft / invalid / archived / pending-confirmation;
- отдельная ссылка на runtime snapshot, если он запрошен.

Минимальные запросы:
- root / children(parent_id, cursor, limit);
- search(query, scope, kinds, cursor, limit);
- breadcrumbs(node_id);
- resolve(node_id);
- context_actions(node_id, selection, principal_context);
- preview_drop(source_ids, target_id, operation, expected_revisions).

Любая мутация — отдельная типизированная команда с command ID, idempotency key, stable IDs, expected revisions (CAS), actor/principal context, validation, RBAC decision, audit event и результатом с новыми revisions.

Перемещение сохраняет ID, если доменная семантика допускает перенос. Копирование создаёт новые ID и перепривязывает внутренние ссылки. Нельзя копировать Point identity как будто это новый физический источник. Cross-station move/copy требует отдельной политики зависимостей и deployment impact preview.

## 8. Runtime overlay — отдельно от дерева

Runtime overlay включает:
- value + engineering unit;
- source timestamp и receive timestamp;
- quality + freshness/stale reason;
- source/driver/device state;
- active alarms / alarm state;
- connection / communication diagnostics;
- Artifact ID + Generation / runtime epoch.

Runtime updates не меняют project revision. Потеря runtime не должна делать дерево недоступным. Offline/stale/fault нельзя маскировать последним сохранённым значением без явной маркировки.

## 9. Drag-and-drop: типизированные сценарии

Каждая операция проходит preview и server-side validation:
- Point → FBD input port: binding/link только при совместимых типах и направлениях.
- Block Catalog → FBD page: новый block instance с новым stable ID.
- Compatible output → input: FBD connection после type/cycle/safety validation.
- Point → Graphics canvas: PointBinding к тому же canonical Point ID.
- Symbol/Template → Graphics canvas: новый GraphicObject instance.
- Page/group → folder: move только при разрешённом ownership/type.
- FBD Page / Graphics Page copy: новые IDs и пересборка внутренних ссылок; внешние canonical Point refs сохраняются.

Запрещены прямые field commands через drag/drop, обход Rust Command Engine, создание физической Point из произвольного текста, неявное приведение несовместимых типов и операции с неопределённой семантикой.

## 10. Legacy Python tree — инвентаризация, не миграция

Предварительная проверка DEV111 выявила:
- endpoints /api/project-station/tree и /api/engineering/tree;
- Python EngineeringTreeService строит вложенный JSON из repository records;
- в projection смешиваются конфигурация и runtime values/quality/timestamps;
- для устройств без network object создаётся synthetic unassigned network;
- для некоторых protocol groups создаются synthetic IDs;
- Graphics repository содержит hard-coded пустые категории;
- часть FBD points выводится из payload FBD Studio, а не из единой канонической Station Point model.

Это preliminary audit DEV111, не полный перечень всех call sites и зависимостей. До удаления составить inventory:
1. Все tree routes и response consumers в HTML/JS.
2. Все Python node builders, repository adapters и persistence models.
3. Все тесты, fixtures, build scripts и документы, запускающие старое дерево.
4. Реальные пользовательские функции: expand/search/rename/import/move/context actions/drag-drop/live values.
5. Классификация: KEEP_AS_REQUIREMENT, REDESIGN_IN_RUST, DROP, LEGACY_DATA_MIGRATION_ONLY.

Не переносить старую JSON-схему и не сохранять Python endpoint как compatibility API. Удалять после замены consumers и прохождения regression tests; до этого legacy помечен non-authoritative/non-target.

## 11. Порядок реализации

1. Завершить inventory Python tree/routes/tests/consumers.
2. Сверить пользовательские задачи с Niagara Workbench и утвердить node taxonomy.
3. Завершить canonical Rust Station / Network / Driver / Device / Point model (#156).
4. Утвердить Rust node taxonomy и пересмотреть read-only projection (#157); не расширять её искусственными узлами.
5. Добавить Graphics canonical model (#158): GraphicPage, GraphicObject, Symbol, Asset, PointBinding.
6. Реализовать полный Rust Tree API: children/search/breadcrumbs/resolve/context actions/drop preview.
7. Реализовать mutations через revision/CAS + RBAC + audit.
8. Подключить HTML5 Workbench к Rust API; реализовать Workspace, Inspector, Palette и typed drag/drop.
9. Перенести только подтверждённые требования/данные, не UI-структуру Python.
10. Удалить Python tree server, endpoints, runtime dependencies и obsolete tests после доказанной замены.
11. Проверить Windows/Linux, большие проекты, empty states, stale revisions, access denial, runtime outage и generation mismatch.

## 12. Acceptance gates

**SPECIFIED**
- Решение об отказе от механической миграции Python tree.
- Niagara workflow review и AVIC canonical hierarchy.
- Runtime overlay separation, typed action/drop contract, legacy audit plan.

**IMPLEMENTED**
- Только после появления Rust domain types, projection/API, mutations, HTML5 workspace и реальных integration adapters.

**TESTED**
- Rust unit/integration: hierarchy, stable IDs, pagination, search, breadcrumbs, empty states, large projects, move/copy, revision conflicts, RBAC, audit.
- HTML5 integration: context menus, default views, tabs, inspector, drag/drop preview/commit, keyboard navigation.
- Runtime: stale/offline/fault overlay, no configuration mutation, generation/epoch fencing.
- Windows + Linux CI, browser tests, security tests, отсутствие Python tree process/API в release package.

**ACCEPTED**
- Только после успешных exact-HEAD CI, full workflow acceptance и подтверждения, что HTML5 Workbench использует исключительно Rust Engineering API. Этот документ сам по себе не означает реализацию или промышленную готовность.


## 13. Расширенный аудит DEV111: consumers и границы владения

Проверка исходников DEV111 показала, что legacy endpoint не является единым каноническим деревом. Это агрегатор нескольких независимых моделей, которые разные рабочие области интерпретируют по-разному.

### Что делает старый EngineeringTreeService
- Читает repository records и строит Project → Station → PhysicalNetwork → ProtocolChannel → Device → Point.
- Отдельно читает PointRuntime snapshot и вкладывает value/unit/timestamp/quality непосредственно в ответ дерева.
- При сбое Runtime использует пустой runtime snapshot; для физических точек затем возможен fallback к сохранённым payload value/timestamp/quality.
- Физические Point берутся из repository entities, а FBD Points отдельно извлекаются из FBDStudioDocument.payload.data.fbdPoints.
- FBD pages/modules повторно разбираются для построения provenance labels.
- ProtocolChannel синтезируется из protocol string, если нет configured channel record; ID формируется из station/network/protocol.
- Для неизвестной network reference создаётся synthetic unassigned PhysicalNetwork.
- WebPageNode подмешиваются под synthetic Repository → Web Application.
- Graphics/Components/Symbols/Assets/Templates возвращаются как hard-coded пустые папки, а не как проекция канонических Graphics entities.
- Repository node явно указывает owns_core_objects=false: это presentation aggregation, а не владелец сущностей.

### Найденные потребители
- ui/static/index.html: Home/project tree разбирает projects → stations → networks → channels → devices → points.
- ui/static/logic.html: FBD Studio читает тот же endpoint для выбора станции и refresh, но Points catalog и FBD Studio documents загружает отдельными API.
- ui/static/repository.html: Web Pages editor использует endpoint только для поиска Station, затем получает WebPageNode из отдельного /api/stations/{station}/web-pages API; Points, Graphics и Assets также загружаются отдельными API.
- ui/app.py: создаёт EngineeringTreeService и публикует /api/engineering/tree; параллельно существует project-station tree route/service.
- build/lib содержит копии Python UI modules; их нужно рассматривать как generated packaging output, а не как второй самостоятельный источник реализации.

### Предварительная классификация
- KEEP_AS_REQUIREMENT: навигация к Project/Station; отображение реально настроенных Network/Device/Point; FBD document/page navigation; Web Pages navigation; point provenance; доступность навигации при отказе Runtime.
- REDESIGN_IN_RUST: все node identities/hierarchy; FBD page/point references; Graphics pages/symbols/assets; context actions; pagination/search; runtime overlay.
- DROP: synthetic ProtocolChannel IDs как canonical entities; synthetic unassigned Network как будто она настроена; hard-coded empty Graphics folders; смешанный config/runtime payload; generated build/lib copy как независимый источник.
- LEGACY_DATA_MIGRATION_ONLY: старые repository records и FBD provenance fields, если они нужны для сопоставления существующих проектов с canonical Station Point / FBD / Graphics models.

### Важная граница удаления
Не удалять EngineeringTreeService или /api/engineering/tree до замены каждого consumer на Rust Engineering API либо отдельный typed API соответствующей подсистемы (например Web Pages API). Старый endpoint не сохраняется как compatibility contract. Source modules и generated build/lib packaging copies должны быть очищены отдельным проверенным изменением.

Этот аудит относится к DEV111 snapshot и не является доказательством отсутствия других call sites во всём репозитории. Перед удалением обязателен repo-wide search и regression test run.

### Зависимость от canonical model #156
Задача #156 прямо фиксирует, что inspected Rust model пока не определяет canonical Station, Network, Driver Instance, Device и Point entities. Поэтому нельзя завершать физическую топологию дерева в #157 до реализации и тестирования этих доменных сущностей. Текущая read-only projection может оставаться узким представлением реально существующих Project/Application/FBD entities, но не должна изображать окончательную AVIC hierarchy.
