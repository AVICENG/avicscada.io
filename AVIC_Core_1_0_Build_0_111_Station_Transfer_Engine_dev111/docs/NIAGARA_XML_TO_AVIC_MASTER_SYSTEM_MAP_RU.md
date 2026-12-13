# Niagara XML → AVIC: единая карта системы и план реализации

Дата среза: 2026-12-13  
Целевая ветка: work/niagara-workbench-html5  
Базовый commit: c42668b49fc125802aa02029f19383ea358c6cbe

## 0. Назначение

Niagara XML — функциональный скелет AVIC. Мы извлекаем из XML назначение модулей, типы, сервисы, views, команды, ресурсы, зависимости и пользовательские сценарии. На их основе строим собственную реализацию, а не копируем внутреннюю реализацию Tridium.

Целевая линия: C protocol workers → Rust canonical model / services / Station Runtime → HTML5/JavaScript Engineering Workbench и Published Operator Runtime. Python в продукт не входит.

Этот документ — единая карта зависимостей и контрольный список. Он не означает, что все перечисленные функции уже реализованы.

## 1. Главная продуктовая цепочка

Engineering Workbench (HTML5/JS)
- Project / Station / Network / Driver / Device / Point tree
- Property Sheet / Inspector / Commands / Discovery
- FBD / Wiresheet editor
- Graphics / mnemonic editor
- Web Application / Page Builder
- Schedules / Alarms / Events / History / Trends
- Users / Roles / Permissions / Licensing
- Build / Validate / Publish / Deploy

Все действия проходят через typed API, revisions, server-side RBAC и audit.

Rust Engineering Core
- Canonical Project + Station model
- Transactional Engineering Store + dependency index
- Module / Type / View / Command registries
- Engineering Tree API
- Point catalog + canonical Point identity
- FBD graph, type checker, compiler, bindings
- Graphics documents, widgets, bindings, snapshots
- Web Page documents, assets, immutable publications
- Validation / artifact builder / deployment coordinator
- Security Gateway / identity / RBAC / audit / licensing
- Alarm / Event / History / Schedule services

Rust Supervisor + Station Runtime
- FBD Scheduler + Point/Signal Runtime
- Quality / freshness / command admission / audit
- Published Runtime HTTP surface
- Worker lifecycle, lease, epoch and process supervision

C workers: BACnet/IP, BACnet MS/TP, Modbus TCP, Modbus RTU, and later drivers.

Ключевое правило: дерево, FBD, Graphics, расписание, тревоги и страницы не создают собственные копии точек. Они ссылаются на одну каноническую Station Point по стабильному ID и revision.

## 2. Реестр исследованных Niagara XML-модулей

Статусы:
- XML подтверждён — пользователь передавал манифест/фрагмент XML в исследовательской серии.
- Назначение подтверждено описанием XML — известно по имени/description/types из переданного манифеста.
- Связь требует XML — зависимость или функциональная связь пока известна лишь по упоминанию.
- Ни один XML-модуль не доказывает готовность соответствующего AVIC-кода.

| Niagara module | Что извлекаем из XML | AVIC functional owner | Evidence |
|---|---|---|---|
| baja | базовые типы платформы; AuthenticationScheme, PasswordAuthenticationScheme, SSOAuthenticationScheme; Role/User/RoleService/UserService и связанные события/настройки | avic-engineering-core, avic-security-core, Rust Session/Auth | XML и перечисленные типы подтверждены |
| bajaux-rt | Open Web User Interface Architecture; runtime web UI support | HTML/JS shell contracts, Rust HTTP/API boundary | XML подтверждён |
| bajaux-ux | UX widgets / web UI components | HTML/JS component registry, shared widgets | XML подтверждён |
| bajaux-wb | Workbench-specific web UI integration | Engineering Workbench shell / view registry | XML подтверждён |
| bajaui-wb | Workbench UI module | menu, tree, workspace, inspector, dock integration | XML подтверждён |
| web-rt | web runtime support | Rust HTTP server / Published Runtime | XML подтверждён; публикация не выводится только из этого модуля |
| web-app servlet config | WbWebWidgetServlet / webwidget mapping | Workbench web view delivery | XML-фрагмент подтверждён; это Workbench Web View Servlet, не доказательство Published Runtime |
| js-ux | JavaScript UX support | HTML/JS client module layer | XML подтверждён |
| bajaScript-ux | BajaScript client-side integration | typed AVIC API adapters; не переносить BajaScript runtime как зависимость | XML подтверждён |
| nsh-wb | Niagara Command Shell Workbench module | AVIC engineering console / diagnostics | XML подтверждён |
| search-ux | UX support for searching in Niagara | unified object search / search results | XML подтверждён |
| kitControl-rt | library of control components | Rust FBD block/type registry, compiler, scheduler | XML подтверждён |
| bacnet-rt | BACnet runtime driver module | C BACnet workers + Rust point/driver model | XML подтверждён |
| bacnet-ux | BACnet UX components | HTML driver/device/point views and property sheets | XML подтверждён |
| bacnet-wb | BACnet Workbench integration | discovery, device/point management, commands | XML подтверждён |
| entityIo-rt | упоминалось как зависимость в других материалах | точную роль пока не назначать без полного manifest XML | найдено упоминание dependency; полный XML не подтверждён |

### Что нельзя считать доказанным

- webwidget не является доказательством operator-facing Published Runtime.
- Наличие User/Role types в baja не доказывает готовые экраны управления пользователями в AVIC.
- Наличие kitControl-rt не доказывает эквивалент Niagara FBD editor/runtime без сопоставления типов, портов, алгоритмов и scheduler semantics.
- Наличие bacnet-rt не доказывает полноту AVIC BACnet driver.
- Полный manifest entityIo-rt пока не подтверждён; нельзя придумывать его типы или описание.
- XML Niagara 4.7.110.32 — исследовательская база. Целевой функциональный эталон пользователя — Niagara 5; различия версий надо отмечать явно.

## 3. Единые интеграционные контракты AVIC-модуля

Каждый функциональный модуль обязан объявлять:
1. Module ID + version — стабильная идентичность и совместимость.
2. Object Types — типы объектов, которыми владеет модуль.
3. Services — Rust service interfaces и жизненный цикл.
4. Views — HTML/JS views, открываемые из общего Workbench.
5. Commands — команды и schema; серверная проверка полномочий обязательна.
6. Inspector — property descriptors, редактирование, validation.
7. Tree contributions — типизированные узлы и дочерние узлы дерева.
8. Dependencies — обязательные/необязательные модули и версии.
9. Runtime contribution — Station Runtime services, если применимо.
10. Permissions + audit — permission scopes и audit events.
11. Tests + evidence — contract tests, integration tests, verified readiness.

Модуль не встраивает собственное меню/дерево/отдельную оболочку. Он регистрирует типы, views, commands и tree contributions в общих реестрах Workbench.

## 4. UI и модульная карта

### 4.1 Engineering Workbench
- Верхнее меню и toolbar.
- Левое дерево проекта; ширина изменяется пользователем.
- Общая центральная workspace с вкладками.
- Inspector справа.
- Нижний dock: Console, Validation, Events, Jobs.
- RU/EN.
- Контекстное меню правой кнопки и меню действий строки.
- Ни один модуль не должен открывать отдельную несвязанную оболочку.

### 4.2 Навигационное дерево

Project
└─ Application / Station
   ├─ Network
   │  └─ Driver
   │     └─ Device / Controller
   │        └─ Points
   ├─ Logic → FBD / Wiresheet
   ├─ Graphics → Mnemoschemes
   ├─ Repository → Web Application → Site / Folder / Page
   ├─ Schedules
   ├─ Alarms / Events
   ├─ History / Trends
   └─ Security / Users / Roles

Дерево — навигация к тем же объектам, которые используют редакторы. Оно не является отдельным хранилищем объектов.

### 4.3 Главный сквозной сценарий: инженер → оператор

1. C worker получает протокольные данные; Rust Supervisor управляет процессом/lease.
2. Rust Station Runtime публикует Point value + quality + timestamp + revision.
3. Engineering Tree показывает устройство и точку.
4. Инженер перетаскивает ту же точку в FBD и/или Graphics.
5. FBD compile/type-check создаёт проверенный Station artifact.
6. Graphics/Page Builder сохраняет стабильные Point IDs и Graphics document references.
7. Validation проверяет scope, revisions, point types, quality policy, assets и permissions.
8. Publish создаёт неизменяемый snapshot страницы + frozen Graphics snapshots + bindings.
9. Operator Runtime читает только опубликованный snapshot и read-only Point Runtime.
10. Команды оператора идут отдельно через Rust Command Engine, server-side RBAC, lease/authority, interlocks, confirmation и audit; прямой write из SVG/HTML запрещён.

Операторский экран — главный конечный результат SCADA. Инженерная среда — средство создания, проверки и публикации этих экранов.

## 5. Срез текущего AVIC source tree

Проверен GitHub tree целевой ветки на commit c42668b49fc125802aa02029f19383ea358c6cbe:
- 92 Rust source files в целевой ветке.
- 0 файлов с расширением .py в дереве этой ветки.
- HTML/CSS/JS Workbench присутствует в web/engineering-tree/.
- Отдельные pages.html и graphics.html существуют в avic_core/ui/static/.
- Rust Engineering API/Core, Station Tree API, Transactional Engineering Store, Point Binding Contract/Store, Web Application typed contract и Runtime/Worker modules присутствуют в дереве. В ходе следующего этапа добавлен DurableWebApplicationStore (revisioned CAS store) в Rust Engineering Core.

### Подтверждённые элементы

| Область | Наблюдение | Граница доказательства |
|---|---|---|
| Workbench shell | web/engineering-tree/index.html, tree.css, tree.js, tree-api.js; дерево, workspace, Inspector, нижние панели и same-origin Engineering API client | код существует; полный acceptance не проверен |
| Canonical Point / FBD bindings | point_binding_contract.rs, point_binding_store.rs, point_dependency_index.rs | часть core реализована; production host/API wiring не подтверждён |
| Graphics editor | graphics.html — самостоятельный editor UI | UI-файл существует; общий shell integration и persistence надо проверить |
| Page Builder | pages.html — Web Application editor; Rust web_application.rs typed model + DurableWebApplicationStore с shared OS lock, revision history, CAS save и reference validation | Document persistence core теперь добавлен; API routes, graphics reference resolver, publish/unpublish/rollback и operator acceptance ещё не подключены |
| Published Runtime | DEV104/107 описывают /published/{station_id}/{page_path}, immutable snapshots и read-only Point Runtime polling | документированный контракт; реализация route не подтверждена просмотренным source tree |
| Security | avic-security-core identity/RBAC/audit source; Security requirements document | foundation есть; production authentication/RBAC enforcement для всех page routes не подтверждён |
| Alarms/Events/History | ALARMS_EVENTS_HISTORY_RU.md описывает разделение; Alarm/Audit services упомянуты как существующие, Event/History — незавершённые | не считать функционально готовыми |
| Deployment | Station artifact/envelope/journal modules есть в Rust tree | не смешивать driver staged-start с полной station deployment; production end-to-end требует отдельной проверки |

### Важная несогласованность ветки

В целевой ветке work/niagara-workbench-html5 теперь есть Rust Web Application typed contract и durable document store. Однако в просматриваемом дереве пока не найдены HTTP routes для /api/web-pages/* и /published/*, Graphics document store/resolver, publish/rollback service и операторская сессия. Это следующий незакрытый интеграционный слой; наличие document store не означает, что публикация уже работает.

## 6. Обязательные архитектурные правила

1. Одна каноническая точка. Tree, FBD, Graphics, Web Pages, History и Alarms ссылаются на один Point ID, а не копируют точку.
2. Единый snapshot. Project, Station, Application, Point bindings и Graphics/Page references должны разрешаться в согласованном committed generation.
3. No direct field write. UI и Graphics не пишут в протокол; только Rust Command Engine.
4. Published snapshot immutable. Черновик и опубликованная версия независимы; rollback переключает опубликованный snapshot и не переписывает черновик.
5. Quality visible. Не-GOOD/STALE/COMM_LOST не отображается как достоверное нормальное значение; небезопасная анимация и команда блокируются.
6. Server-side security. Скрытие кнопки не является защитой; каждый endpoint проверяет роль, объектный scope, CSRF/session и audit.
7. No fake runtime. Demo values и mock API всегда явно маркируются и не входят в readiness.
8. No Python in product. UI/runtime/build/test path не должен зависеть от Python; Rust + HTML/JS + C workers.
9. One Workbench shell. Module views регистрируются в общей workspace; отдельные оболочки постепенно интегрируются без потери функций.
10. PC/JACE parity. Published Runtime и Station Runtime не должны требовать полной Engineering Workbench для исполнения.

## 7. Niagara 5 ↔ AVIC functional compliance matrix — baseline

Проценты не проставляются до запуска тестов и просмотра полного source path. Наличие файла не равно готовности функции.

| Функция Niagara | AVIC subsystem | Что нужно доказать | Readiness |
|---|---|---|---:|
| Workbench shell / Nav tree | HTML Workbench + Engineering Tree API | UI tests, live API, tree actions, menus, resize, RU/EN | TBD |
| Object/property views | module/view/inspector registry | type descriptors, view routing, edit validation, commands | TBD |
| Driver/device/point model | C workers + Rust engineering/runtime | discovery → stable IDs → live values/quality → reconnect | TBD |
| FBD / Wire Sheet | FBD graph/compiler/scheduler | type parity, graph edits, compile, runtime execution, restart | TBD |
| PX / Graphics | Graphics document/editor/runtime | SVG/widget library, geometry, bindings, quality, frozen snapshot | TBD |
| Web Application / Pages | Page Builder + Published Runtime | save, publish, public route, auth, immutable versions, operator browser | TBD |
| Schedules | Scheduler service/editor | calendar, exceptions, DST, execution, audit, runtime restart | TBD |
| Alarm Console | Alarm Manager + UI | lifecycle, ack independent from source clear, priorities, routing | TBD |
| Events / Audit | Event Manager + Audit Service | distinct event/audit semantics, identity, tamper evidence | TBD |
| History / Trends | History Manager + trend views | interval/on-change, quality, retention, chart, export | TBD |
| Users / Roles / Permissions | Security Core + UI | login/session, RBAC object scopes, revoke, audit, MFA policy | TBD |
| Licensing | License service + UI | Host ID, signed offline license, limits, revocation, tamper tests | TBD |
| Platform / Station deployment | Engineering Core + Supervisor + Station Runtime | signed artifacts, stage/activate/confirm/rollback, fencing, JACE parity | TBD |

## 8. Порядок реализации

### Gate A — единая модель модулей
- Зафиксировать manifest registry и зависимости.
- Связать object types → views → inspector → commands → permissions.
- Каждый XML module переводить в AVIC module descriptor и testable contract.

### Gate B — инженерный объектный контур
- Project/Station/Network/Driver/Device/Point tree.
- Object resolver, canonical point catalog, live values and quality.
- Общий Inspector/command routing.

### Gate C — Logic и Graphics
- FBD editor/compiler/runtime на одной canonical Point model.
- Graphics editor/runtime с библиотекой SVG и bindings.
- Drag point from tree → FBD/Graphics, сохраняется стабильный ID.

### Gate D — Operator Web Application
- Rust Page Store + asset store + publish snapshot service + public route.
- Frozen Graphics snapshots и bindings.
- Operator login/session/RBAC; read-only live updates.
- Команды только через Command Engine с подтверждением/interlocks/audit.
- Приёмка на отдельном браузере без Engineering Workbench.

### Gate E — эксплуатационные сервисы
- Schedules, Alarms, Events, History, Trends.
- Users, Roles, Licensing.
- Offline behavior, restart/recovery, backup/restore, performance/load tests.

### Gate F — промышленная приёмка
- Linux/Windows CI.
- Failure injection, long-running tests, reconnect/restart, concurrency.
- PC/Controller parity and constrained-resource tests.
- Никаких readiness claims без конкретного теста и commit SHA.

## 9. Правило обновления карты при каждом новом XML

1. Добавить/обновить запись в реестре модуля.
2. Извлечь зависимости и типы из XML, не угадывать отсутствующие сведения.
3. Обновить схему связей модулей.
4. Назначить AVIC Rust owner и HTML/JS views.
5. Добавить API/type/permission contracts и tests.
6. Обновить Niagara 5 compliance row.
7. Указать evidence: путь, commit SHA, тесты, результат.
8. Если исходник или XML не найден, записать NOT VERIFIED, не восстанавливать выдуманное содержимое.

Следующий технический приоритет: проверить реальный Rust backend для /api/web-pages/* и /published/* на всех целевых ветках; затем довести сквозной сценарий «создать мнемосхему → привязать canonical points → опубликовать → открыть оператором → видеть live values». Это связывает UI, FBD/Graphics, Point Runtime, Security и Published Runtime в один продуктовый результат.


## 10. Уточнение после проверки исторических веток: найден legacy Page/Graphics backend

Дополнительно проверены ветки feat/rust-http-host-v1, feat/rust-http-host-static-workbench-v1 и feat/html5-rust-engineering-tree-consumer-v1. В них обнаружены:
- Python package avic_core/web_pages (models.py, assets.py, service.py);
- Python package avic_core/graphics (models.py, service.py, binding_engine.py, SVG libraries);
- Python tests для Page Builder и point binding;
- отдельный Rust HTTP host и Rust Engineering API для защищённого read-only Engineering Tree.

Это важное историческое свидетельство: Page Builder/Graphics workflow ранее имел серверную реализацию и тесты. Но этот backend написан на Python и не должен переноситься в целевой продукт. Он является только источником поведения/правил для портирования в Rust. Не использовать build/lib копии и не возвращать Python runtime, tests, packaging или CI dependencies в AVIC.

### Семантика, которую необходимо сохранить при Rust-переносе

Из найденного legacy Page Service:
- дерево Web Application: Site / Folder / Page, station-scoped;
- optimistic revision / conflict checks;
- проверка геометрии и допустимых типов блоков;
- проверка URL scheme и безопасная обработка пользовательского содержимого;
- назначенная мнемосхема должна принадлежать той же странице/станции;
- point widget ссылается на стабильный Core Point ID;
- проверка, что точка существует и принадлежит той же станции;
- publication snapshot, история версий, rollback и unpublish;
- published route отделён от редакторского preview;
- live values читаются из Point Runtime; качество должно оставаться видимым;
- SVG/HTML не имеет прямого доступа к полевому write.

Из найденного legacy Graphics Service:
- GraphicDocument station-scoped;
- элементы принадлежат конкретному документу;
- символы берутся из каталога, включая custom SVG, ограниченные станцией;
- PointBinding хранит стабильный point_id и target role/property;
- физические и FBD-exposed points должны появляться в одном каталоге;
- сохранение проверяет revision, ownership, IDs, геометрию, symbol и bindings;
- graphics editor сам не выполняет runtime/field writes.

### Rust-целевая раскладка портирования

| Legacy behavior (не код) | Целевой Rust owner | HTML/JS consumer |
|---|---|---|
| WebPageNode tree + CRUD + revision | avic-web-application-core (новый Rust crate или модуль Engineering Core) | Page Builder |
| Repository assets + MIME/signature/size/scope validation | Rust Repository Asset Service | asset picker / image component |
| Page layout validation + safe URL/content policy | Rust Page Validation Service | Page Builder diagnostics |
| Publish snapshot + version history + rollback/unpublish | Rust Publication Service | Publish controls + publication history |
| Published route + operator read model | Rust Published Runtime HTTP routes | Operator Runtime, independent of Workbench |
| Graphics document + element persistence | Rust Graphics Core | Graphics Workbench view |
| SVG symbol catalog + custom asset ownership | Rust Graphics Library Service | Palette |
| Point bindings + evaluator + quality policy | Rust canonical Point/Graphics binding service | Inspector + Operator Runtime |
| Operator commands | Rust Command Engine only | operator action controls |

### Новая проверенная граница

В ветке feat/rust-http-host-v1 Rust HTTP host содержит login/session handling и подключение Rust Engineering Tree API. Просмотренный Rust Engineering API является read-only tree router. В просмотренном source tree не найдены Rust реализации WebPageNode store, publication service, Graphics document store и Published Runtime route.

Следовательно, правильная работа — не возвращать legacy Python backend, а портировать его поведение в Rust и подключить существующие HTML/JS editors к Rust endpoints. Пока Rust Page/Graphics backend не найден в другой целевой ветке или не реализован, эти функции не могут получить readiness выше NOT VERIFIED.



## 10. Изменения, зафиксированные после базового среза

- Commit a5b31133d3d38f5c2f46aed81296021e30b18244: добавлен `web_application_store.rs` — durable revisioned Web Application store.
- Commit b55a39eae1f5f5f453248c480eae8205064495e7: атомарная замена файла адаптирована для Windows через MoveFileExW; Unix использует rename + directory sync.
- Commit 185a8e16181247f88bbe513a6626c525235f8b14: модуль зарегистрирован в `avic-engineering-core/src/lib.rs`.

Функциональность store:
- Create revision 1 без перезаписи существующего документа.
- Load с повторной полной валидацией.
- Save с compare-and-swap по expected revision.
- Неизменяемые revision envelope files + current document pointer.
- Shared `.avic-project-store.lock` — синхронизация с Project/Station transactional store и point binding store.
- Ограничение размера документа, actor validation, безопасные временные файлы и atomic replace для Linux/Windows.
- Тесты в исходнике: create/load/update, stale writer conflict, unknown Point binding rejection.

Проверка: commits зафиксированы в GitHub branch. Rust compilation, rustfmt, Clippy и Linux/Windows tests ещё НЕ запускались; readiness не повышается до появления CI evidence.

Следующий этап: добавить API endpoints поверх этого store, получать PointValidationContext из committed Engineering Snapshot, подключить Graphics reference registry, а затем отдельный Published Runtime route с end-user authentication и read-only live Point polling. Нельзя включать publish до готовности этих зависимостей.
