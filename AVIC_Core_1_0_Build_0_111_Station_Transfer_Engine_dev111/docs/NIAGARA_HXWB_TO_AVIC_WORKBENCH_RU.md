# Niagara hx-wb → AVIC Workbench: функциональная карта

**Назначение:** использовать предоставленный манифест Niagara `hx-wb` 4.7.110.32 вместе с Zebra Bajaux CSS как функциональный и визуальный reference. Это не перенос кода Tridium и не добавление зависимостей Niagara.

## Архитектурное решение AVIC

- **Rust Core** владеет канонической инженерной моделью, правами, валидацией, командами, runtime и API.
- **HTML5 / JavaScript** реализует Workbench, редакторы, представления, bindings и пользовательские взаимодействия.
- **C workers** выполняют изолированный протокольный I/O под управлением Rust Supervisor.
- UI не обращается к драйверам напрямую и не исполняет полевые команды в обход серверной проверки/Command Manager.
- Python не является частью целевой архитектуры, интерфейса, сборки или runtime.

## Карта компонентов Niagara и целевых возможностей AVIC

| Niagara hx-wb | Роль в Niagara | Целевой компонент AVIC | Критерий приёмки |
|---|---|---|---|
| `HxNavContainerView` | Контейнер навигационных представлений | Nav Tree + View Host | Выбор Project/Station/Network/Driver/Device/Point открывает контекстное представление того же canonical ID |
| `HxPathBar` | Путь к текущему объекту | Locator / Breadcrumb | Путь строится из canonical IDs; переход назад/вперёд сохраняет историю |
| `HxPropertySheet` | Таблица свойств | Inspector / Property Sheet | Типизированные поля, read-only состояния, валидация, dirty-state и сохранение через API |
| `HxSlotSheet` | Слоты/метаданные объекта | Object Metadata Inspector | Слоты, типы, flags и происхождение данных видны без дублирования модели |
| `HxPxView`, `HxHtmlPxView` | Представления страниц | Page / Mnemoscheme Host | Страница открывается как документ Workbench с общими вкладками, состоянием сохранения и правами |
| `HxPxBinding`, `HxPxValueBinding` | Привязка виджетов к значениям | Typed Binding Runtime | Binding ссылается на canonical Point/Signal ID, имеет тип, направление, quality и policy записи |
| `HxPxGraphics`, `HxPxMedia` | Графические ресурсы | SVG / HVAC Graphics Library | Символы масштабируются, имеют параметры и связываются с Point/Signal через binding |
| `HxPxToolbar` | Панель команд представления | Contextual View Toolbar | Команды зависят от типа представления, прав и состояния объекта |
| `HxPxSplitPane` | Разделение областей | Resizable Workbench Panes | Nav/Palette, workspace и нижний dock изменяют размер и сохраняют ограничения |
| `HxCollectionTable`, `TableView`, `HxTable` | Коллекции и таблицы | Point / Device / Alarm / History Tables | Сортировка, фильтрация, виртуализация, выбор строки и переход к Inspector |
| Field Editors (`HxNumericFE`, `HxBooleanFE`, `HxEnumFE`, `HxTimeFE`, `HxPasswordFE`) | Типизированные редакторы | Typed Property Editors | Редактор выбирается по Rust contract/type; сервер повторно валидирует запись |
| `HxWebWidget`, `HxPxWebBrowser` | Встраиваемое web-содержимое | Restricted Web View | Только разрешённые origins/capabilities; sandbox и политика безопасности |
| `HxDirectoryList` | Просмотр файлов | Artifact / Resource Browser | Доступ только к разрешённым ресурсам через API, без произвольного filesystem access |

## Общая модель View + Binding

1. Пользователь выбирает объект в Nav Tree.
2. Workbench получает доступные views для типа объекта и его permissions.
3. View Host открывает документ в общей вкладочной области.
4. Представление запрашивает данные через typed API contracts.
5. Binding разрешается в canonical Point/Signal ID и подписывается на runtime updates.
6. Команда записи проходит серверную авторизацию, проверку типа/диапазона, audit и Command Manager policy.
7. UI отображает подтверждённое readback отдельно от отправленного command intent.

Binding не хранит отдельную копию значения и не становится владельцем точки. Источник истины — Rust Point/Signal Runtime и canonical engineering model.

## Правила безопасности

- Никаких прямых UI → C worker вызовов.
- Никаких полевых записей из preview или offline editor.
- Read, write, override, acknowledge и configuration change — разные разрешения и команды.
- Пароли и секреты не отображаются как обычные значения Inspector.
- Встроенное web-содержимое ограничено allowlist и sandbox.
- BACnet clock sync допускается только при явном разрешении.
- Ошибки, stale revision, quality и отсутствие связи должны быть видимы, а не маскироваться успешным состоянием.

## Визуальный reference Zebra CSS

Переносим принципы, а не исходные Niagara selectors/runtime:
- layered WebShell и terraced surfaces;
- глубокая графитовая внешняя оболочка;
- светлая рабочая поверхность с закруглением;
- контекстное меню с контрастным hover;
- Property Sheet, таблицы, TitlePane и scrollbars;
- Source Sans Pro — только после проверки лицензии и добавления собственного локального font asset.

Цвета Niagara с синим/голубым оттенком заменяются нейтральной графитовой и тёплой серой палитрой AVIC. Селекторы `.WebShell`, `.TitlePane`, `.ux-*` из исходника не считаются совместимыми с DOM AVIC без отдельного адаптера.

## Текущее подтверждённое состояние

- Ветка интерфейса: `feat/workbench-tridium-classic-chrome`.
- Основной HTML Workbench: `rust/avic-engineering-api/ui/workbench.html`.
- В файле присутствуют оболочка, Nav, Palette, Locator/Toolbar, центральный canvas, dock, Inspector, Watch, контекстное меню и сетевые/драйверные диалоги.
- Zebra-inspired CSS skin добавлен отдельным scoped style block поверх существующего DOM.
- Наличие DOM/обработчиков не доказывает полную функциональность Niagara-equivalent workflow.
- Браузерная визуальная приёмка и CI для последнего UI-коммита должны быть выполнены отдельно.

## Правило readiness

Проценты не назначаются по наличию класса, меню, CSS или плана. Каждая строка функциональной матрицы получает readiness только после проверки реализации, тестов и пользовательского сценария. Пока доказательства не собраны, статус — **не оценён**, а не 0% и не «готово».

## Очерёдность реализации

1. View registry и единый View Host на canonical object IDs.
2. Typed Property Sheet / Inspector с серверной валидацией и revision.
3. Typed Binding contract: source, type, direction, quality, permissions, update policy.
4. Page/Mnemoscheme editor и SVG binding.
5. Общие таблицы и field editors.
6. Security acceptance: permissions, audit, CSRF/origin, sandbox, no direct worker path.
7. Сквозные тесты Project → Point → Inspector → Page Binding → Runtime readback.


## Дополнение: Niagara `html-wb` 4.7.110.32 — HTML runtime и границы доверия

Предоставленный второй манифест `html-wb` описывает HTML support module, а не только отдельный Workbench view. Его зависимости показывают, какие подсистемы Niagara связывает с HTML-представлениями:

| Группа зависимостей Niagara | Что это означает для функциональной модели | Эквивалент AVIC |
|---|---|---|
| `bajaScript-ux`, `bajaux-ux`, `bajaux-rt`, `js-ux`, `bajaui-wb` | Клиентская UX/JavaScript-среда и UI-компоненты | Собственный HTML5/JS UI runtime и компонентная библиотека; без Baja/Bajaux |
| `web-rt`, `jetty-rt`, `net-rt`, `fox-rt` | Web/network transport и серверная связь | Rust HTTPS/API gateway, сессии, WebSocket/SSE при необходимости; не переносить Jetty/FOX |
| `control-rt`, `box-rt`, `entityIo-rt` | Управляющая модель и I/O сущности | Rust Station Runtime, typed Point/Signal model; C workers остаются изолированными исполнителями протоколов |
| `gx-rt`, `gx-wb`, `chart-rt` | Графика, views и графики трендов | SVG/Mnemoscheme renderer, reusable graphics, trend charts |
| `alarm-rt`, `history-rt`, `bql-rt`, `query-rt` | Тревоги, история и запросы | Rust Alarm/Event + History services, типизированный query API |
| `workbench-wb`, `nsh-wb`, `pdf-wb` | Инженерная оболочка, shell tools и документы | AVIC Workbench, диагностическая консоль с RBAC, artifact/PDF viewer |
| `file-rt`, `platform-rt` | Файлы и platform services | Ограниченный Artifact Store и Rust platform/deployment services |

### Что нельзя переносить из манифеста буквально

- `vendor="Tridium"`, Niagara module names и их package boundaries — это идентификаторы чужой платформы, не архитектурные требования AVIC.
- `java-permissions` не являются готовой моделью безопасности. Их нельзя конвертировать в широкие AVIC capabilities.
- Разрешения Niagara на filesystem, сокеты, getenv, clipboard, AWT, setIO, shutdown hooks и изменение потоков не дают оснований выдавать такие полномочия AVIC UI или плагинам.
- `*:1-100000` — широкая сетевая маска Niagara, не образец для AVIC firewall policy.
- `runtimeProfile="wb"` и `autoload/installable` описывают жизненный цикл модуля Niagara; в AVIC это разделяется на Engineering UI deployment и отдельный Station Runtime deployment.

### Обязательная модель безопасности AVIC

1. Browser UI не получает произвольный filesystem, process, environment или raw socket доступ.
2. Все API endpoints проверяют session, CSRF/origin policy, RBAC и scope объекта на сервере.
3. WebSocket/SSE соединения аутентифицируются и повторно проверяют разрешения на подписки и команды.
4. HTML widgets и сторонние представления запускаются с минимальными capabilities; внешние origins — только через allowlist и sandbox.
5. C workers не получают сетевые/файловые полномочия от браузера. Их lifecycle и leases принадлежат Rust Supervisor.
6. Диагностика, экспорт, PDF и artifact access выполняются через отдельные Rust API с аудитом.
7. Никаких Niagara Java/Jetty/Baja dependencies и никакого Python в AVIC product/runtime/build.

### Архитектурный вывод

`hx-wb` описывает **Workbench component model**, а `html-wb` — **HTML integration/runtime dependency envelope**. Вместе они дают более полную карту Niagara: оболочка и редакторы должны быть связаны с графикой, трендами, тревогами, историей, запросами, сетевым API и управляемым доступом к ресурсам. В AVIC эти связи реализуются нативными Rust services и HTML5/JS клиентом, а не копированием Niagara module graph.


## Дополнение: Niagara `gx-rt` 4.7.110.32 — базовая графическая модель

Манифест `gx-rt` — это runtime-графическая библиотека Niagara, а не готовый редактор мнемосхем. Он задаёт примитивы геометрии, стилей и преобразований, на которых могут строиться графические представления.

| Niagara type | Смысл графического примитива | Целевой эквивалент AVIC |
|---|---|---|
| `Brush` | Заливка фигуры | SVG fill/style token |
| `Color` | Цвет | Токен палитры с темой и состоянием |
| `Pen` | Контур, толщина и стиль линии | SVG stroke contract |
| `Font` | Параметры текста | Типизированный SVG/text style |
| `Geom` | Базовая геометрия | Геометрическая модель SVG-элемента |
| `Point`, `Size`, `Insets` | Координаты, размеры, внутренние отступы | Layout/geometry primitives |
| `RectGeom`, `EllipseGeom`, `LineGeom` | Прямоугольник, эллипс, линия | SVG rect/ellipse/line |
| `PolygonGeom`, `PathGeom` | Многоугольник и произвольный контур | SVG polygon/path |
| `Image` | Графический ресурс | Управляемый image asset с MIME/type/size policy |
| `Transform` | Геометрическое преобразование | SVG transform с нормализованной моделью |

### Архитектурные решения AVIC

1. **SVG — формат отображения, не источник инженерной истины.** Геометрия и оформление символа могут храниться в графическом документе; значения, типы, quality, права и команды принадлежат Rust Point/Signal Runtime и canonical engineering model.
2. **Graphics Library — отдельный реестр ресурсов.** Символы AHU, клапанов, заслонок, вентиляторов, насосов и других элементов должны быть переиспользуемыми, версионируемыми и расширяемыми без переписывания Workbench.
3. **Typed bindings отделены от геометрии.** Символ может иметь входы/выходы и binding contracts; binding указывает на canonical Point/Signal ID и объявляет тип, направление, единицы, quality policy и write policy.
4. **Трансформации и координаты нормализованы.** Масштабирование, поворот, перемещение и группировка не должны менять инженерную идентичность привязанных объектов.
5. **Ресурсы проверяются до публикации.** SVG/изображения проходят проверку размера, MIME, ссылок, внешних ресурсов и допустимых элементов; запрещаются произвольные script/event handlers и неразрешённые внешние URL.
6. **Runtime и Editor разделены.** Published Station Runtime отображает проверенные графические артефакты и обновляет bindings; Engineering Workbench редактирует их и публикует новую версию через Rust API.
7. **C workers не участвуют в рендеринге.** Протокольные workers поставляют данные в Rust Runtime; браузер получает только разрешённую модель и потоки обновлений через API.

### Границы манифеста

- `gx-rt` зависит только от `baja` и объявляет `gx-wb` и `gx-ux` как отдельные module parts. Это подтверждает разделение графической runtime-основы и UI-интеграции, но не раскрывает полный контракт редактора или формат графических документов.
- Niagara `java-permissions` (широкие socket/file permissions, thread и process privileges) не переносятся в AVIC.
- В AVIC не добавляются Niagara Baja/GX runtime, Java dependencies или Python. Реализация — собственные Rust contracts/services и HTML5/JavaScript/SVG.

### Критерий приёмки графической подсистемы

Инженер создаёт/редактирует графическую страницу, размещает и группирует символы из библиотеки, настраивает typed bindings к реальным Point/Signal ID, сохраняет и публикует артефакт. Station Runtime отображает страницу, показывает quality/stale/disconnected состояния и подтверждённый readback; разрешённая команда проходит Rust authorization/validation/Command Manager, а изменение видно на мнемосхеме после readback. Тесты должны покрывать некорректные bindings, запрещённые SVG-ресурсы, устаревшие revision и отсутствие прав.
