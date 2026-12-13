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


## Дополнение: Niagara `gx-wb` 4.7.110.32 — Workbench graphics integration

Манифест `gx-wb` связывает графическую runtime-основу `gx-rt` с инженерной средой Workbench и файловыми ресурсами. В нём объявлен тип `ImageDecoder` (`BImageDecoder`). Сам манифест не раскрывает полный набор экранов/инструментов графического редактора, поэтому не следует приписывать ему неподтверждённые функции.

| Элемент манифеста | Подтверждённый смысл | Решение AVIC |
|---|---|---|
| `gx-rt` dependency | Workbench graphics использует общую графическую runtime-модель | Editor и Station Runtime используют единые versioned graphics contracts |
| `baja` dependency | Niagara object/type foundation | Собственные Rust-owned document, symbol и asset contracts; без Baja |
| `file-rt` dependency | Интеграция с файловыми ресурсами | Resource/Artifact Browser через ограниченный Rust API, не прямой доступ браузера к файловой системе |
| `ImageDecoder` | Декодирование графических изображений | Изолированный asset validation/decode pipeline с allowlist форматов, лимитами размеров/памяти и проверкой MIME/content |
| `runtimeProfile="wb"` | Workbench-side module | Инструменты редактирования размещаются в Engineering Workbench; опубликованный документ исполняется в Station Runtime |

### Требования к AVIC Graphics Editor

1. **Документ страницы** хранит версионируемые symbol instances, геометрию, стили, слои/группы и typed binding references. Canonical Point/Signal IDs остаются во владении Rust model.
2. **Asset pipeline** принимает только разрешённые форматы, проверяет фактический content type, размер файла, размеры изображения и декодирование. Ошибка декодирования блокирует публикацию, а не приводит к пустому/непредсказуемому изображению.
3. **Безопасный SVG**: запрет script, inline event handlers, опасных ссылок, внешних ресурсов и неконтролируемых data URI; все ресурсы разрешаются через versioned asset IDs.
4. **Редактор и runtime разделены**: редактор создаёт/изменяет draft; Rust validation проверяет документ; publish создаёт immutable version; Station Runtime загружает только опубликованный проверенный артефакт.
5. **Никакого прямого файлового доступа** из UI. Импорт, экспорт и управление ресурсами проходят через Rust Artifact API с RBAC, audit и ограничением путей/размеров.
6. **Декодирование недоверенных файлов изолировано** и ограничено по CPU/памяти/времени; декодер не получает сетевые, process или произвольные filesystem capabilities.
7. **Никакого UI → C worker пути**: графический редактор работает с engineering model и Rust APIs; полевые данные поступают через Point/Signal Runtime.

### Критерий приёмки

Инженер импортирует разрешённый SVG/растровый asset, система валидирует и сохраняет его как версионированный ресурс, затем размещает его в документе и связывает символ с canonical Point/Signal ID. Некорректный/опасный asset отклоняется с диагностикой. После публикации Station Runtime показывает именно опубликованную версию; изменение draft не меняет работающую страницу до следующей успешной публикации. Проверяются RBAC, audit, revision conflict, ограничения размера и отказ декодера.

### Что манифест не доказывает

Наличие `ImageDecoder` не доказывает наличие в `gx-wb` полноценного визуального редактора, библиотеки HVAC-символов, drag-and-drop, binding editor или publish workflow. Для точного восстановления этих функций нужны типы/документация других графических модулей и наблюдение реального Workbench. В AVIC эти функции остаются требованиями к реализации, а не заявленной готовностью.

### Безопасность

Разрешения Niagara на clipboard, getenv, exitVM, потоки, произвольные сокеты и filesystem/logging не переносятся в AVIC. Импорт/экспорт реализуется через Rust API; browser sandbox и asset decoder получают минимальные полномочия.


## Дополнение: Niagara `gx-ux` 4.7.110.32 — JavaScript graphics utilities

Манифест `gx-ux` описывает UX-профиль графической подсистемы. Он зависит от `js-ux`, `web-rt`, `net-rt`, `baja` и `file-rt`, а также объявляет тип `GxJsBuild` (`com.tridium.gx.ux.BGxJsBuild`).

| Элемент | Что подтверждает манифест | Решение AVIC |
|---|---|---|
| `runtimeProfile="ux"` | Отдельный UX-профиль graphics module | Графические JS-инструменты и клиентские компоненты отделены от Rust Station Runtime |
| `js-ux` | Зависимость от JavaScript UX-среды Niagara | Собственная модульная JS/TypeScript UI-библиотека с явными контрактами |
| `web-rt`, `net-rt` | Связь UX-модуля с web/network runtime Niagara | Клиент общается только с Rust API и разрешёнными realtime-каналами |
| `file-rt` | Зависимость от файловых ресурсов | Assets загружаются/сохраняются через Rust Artifact API |
| `GxJsBuild` | Зарегистрированный тип сборки JavaScript graphics resources | AVIC Graphics Build Pipeline: проверка, сборка и версионирование графических JS-ресурсов |

### Архитектурное решение AVIC

1. Graphics UI package, Graphics Editor и Station renderer используют общие versioned contracts, но имеют разные entry points и полномочия.
2. Graphics Build Pipeline принадлежит Rust: он проверяет ссылки на assets, версии символов, binding contracts, допустимые SVG-элементы и зависимости перед публикацией.
3. JavaScript отвечает за интерактивное редактирование и отображение; он не является владельцем canonical engineering model и не выполняет полевые команды.
4. Собранные графические артефакты должны быть воспроизводимыми и привязанными к revision; Station Runtime загружает только проверенную опубликованную версию.
5. Никакие Niagara Baja/Java modules, сетевые разрешения или файловые полномочия не переносятся в AVIC. Python не добавляется ни в UI, ни в graphics build pipeline.

### Что манифест не доказывает

`GxJsBuild` подтверждает наличие зарегистрированного JavaScript build type, но сам по себе не раскрывает формат входных файлов, команды сборки, editor UI, binding semantics или runtime renderer. Эти детали нельзя считать реализованными или готовыми без дополнительных исходных материалов и тестов.

### Критерий приёмки

Изменение графического JS-компонента проходит детерминированную Rust-owned проверку/сборку, формирует versioned artifact, проходит тесты совместимости с Graphics contracts и может быть опубликовано без изменения активной Station версии до успешного deployment. Проверяются некорректные зависимости, отсутствующие assets, несовместимые binding contracts и откат на предыдущую опубликованную версию.


## Дополнение: Niagara `bajaScript-ux` 4.7.110.32 — JavaScript API и расширяемость BajaScript

Манифест `bajaScript-ux` описывает UX-модуль Building Automation JavaScript Library. Он связывает JavaScript-слой с history, web/network, platform, control, query, graphics, alarm, entity I/O и file подсистемами Niagara. Объявлены два типа расширения: `IBajaScriptTypeExt` и `BajaScriptTypeExt`.

| Элемент манифеста | Подтверждённое значение | Архитектурный вывод для AVIC |
|---|---|---|
| `runtimeProfile="ux"` | Модуль относится к UX-профилю | Клиентская JS-библиотека отделена от Station Runtime |
| `IBajaScriptTypeExt` | Интерфейс расширения типов BajaScript | AVIC нужен явный контракт расширения типов/представлений, зарегистрированный и проверяемый Rust |
| `BajaScriptTypeExt` | Базовый тип расширения BajaScript | AVIC extensions получают versioned manifest, declared capabilities и совместимость API |
| `history-rt`, `alarm-rt`, `chart-rt` | JS-модуль интегрирован с историей, тревогами и графиками | JS-компоненты используют унифицированные Rust read/query APIs для history, alarms и trends |
| `control-rt`, `entityIo-rt`, `box-rt` | Связь с control и I/O моделью | UI видит типизированные engineering objects; управление выполняется только через Rust Command Manager |
| `bql-rt`, `query-rt` | Запросы к данным/объектам | AVIC предоставляет ограниченный typed query API с пагинацией, фильтрацией и лимитами |
| `web-rt`, `net-rt`, `jetty-rt`, `fox-rt` | Web/network transport Niagara | AVIC использует Rust API gateway и разрешённые realtime-каналы; Niagara transport не переносится |
| `gx-rt`, `file-rt`, `platform-rt` | Графика, ресурсы и platform services доступны JS-модулю | Assets и platform actions доступны через узкие Rust API, а не прямые системные полномочия |
| `installation noRunningStation="true"` | Установка модуля требует состояния без работающей Station | Это lifecycle-ограничение Niagara installer, не требование к AVIC UI; deployment AVIC должен иметь собственную безопасную процедуру обновления |

### Что следует реализовать в AVIC

1. **Extension Registry под управлением Rust.** Каждое расширение объявляет уникальный ID, версию, совместимость с AVIC API, типы/представления, зависимости и capabilities. Rust проверяет manifest до загрузки.
2. **Типовые расширения без подмены модели.** JS может добавлять renderer, inspector editor, table column, command presentation или графический widget для известного Rust-owned type. Он не может самовольно создавать вторую canonical model или менять типовую семантику.
3. **Стабильный JS API.** Версионированные интерфейсы для чтения объектов, подписок, запросов, локализации и UI-регистрации. Любая запись идёт через авторизованную Rust command API.
4. **Разделение capabilities.** Read, subscribe, write, acknowledge, configure, import/export и deploy — отдельные разрешения. Расширение получает только явно объявленные и выданные права.
5. **Контроль ресурсов.** Ограничения CPU/памяти, размера payload, числа подписок и частоты обновления; корректная отмена подписок при закрытии вкладки/сессии.
6. **Совместимость и откат.** Неподдерживаемая версия API или отсутствующая зависимость блокирует активацию расширения; обновление сначала проверяется, а предыдущая версия остаётся доступной для rollback.
7. **Безопасный query слой.** JS не получает прямой доступ к внутренним таблицам, файлам, сокетам или произвольным объектам runtime; запросы проходят typed API, RBAC, ограничения стоимости и audit при необходимости.

### Границы доказательств

Манифест подтверждает зависимости, UX-профиль, installer flag и два типа расширения. Он **не раскрывает** JavaScript API, формат расширений, модель sandbox, lifecycle hooks, конкретные методы запросов или поведение редакторов. Нельзя объявлять эти функции AVIC реализованными на основании одного XML.

### Критерий приёмки AVIC

Установить тестовое JS-расширение с manifest, которое регистрирует собственный Inspector editor и read-only view для существующего Rust-owned типа. Проверить успешную загрузку при совместимой версии API; отказ при несовместимой версии/необъявленной зависимости; запрет невыданной capability; отмену realtime-подписки при закрытии view; отсутствие прямого доступа к filesystem/network/worker; корректный rollback расширения. Отдельно проверить, что запись значения доступна только через Rust authorization, validation и Command Manager.

### Безопасность и границы платформы

Широкие Niagara Java permissions на файлы, сокеты, environment, process exit, clipboard, потоки и shutdown hooks не являются моделью AVIC. JS extensions не получают системные полномочия. В продукт не добавляются BajaScript/Java runtime или Python; AVIC реализует собственную HTML5/JavaScript extension API поверх Rust-owned contracts.


## Дополнение: Niagara `bajaui-wb` 4.7.110.32 — UI Framework Workbench

Манифест `bajaui-wb` объявляет широкий набор UI-типов Niagara: базовые widgets, окна и диалоги, меню/toolbar, panes, tree/table, bindings, редакторы, wizard, bookmarks, файловые chooser/view, PX-компоненты и интерфейсы меню/toolbar. Зависимости: `gx-rt`, `net-rt`, `baja`, `entityIo-rt`, `file-rt`, `gx-wb`, `fox-rt`.

### Функциональные группы и соответствия AVIC

| Niagara-типы | Что подтверждает манифест | Компоненты/контракты AVIC |
|---|---|---|
| `Widget`, `WidgetShell`, `WidgetApplication`, `NiagaraWidgetApplication` | Базовая модель UI-компонентов и приложений | Component Registry, View Host, жизненный цикл view/widget |
| `Frame`, `Window`, `Dialog`, `RoundedDialog`, `OptionDialog`, `ReplaceDialog` | Окна и диалоговые сценарии | Модальные/немодальные диалоги, подтверждение опасных команд, единый focus management |
| `MenuBar`, `Menu`, `MenuItem`, `ActionMenuItem`, `SubMenuItem`, `Accelerator`, `IMenu*` | Командная модель меню и горячих клавиш | Единый Command Registry, контекстные меню, shortcuts, RBAC-aware visibility и execution |
| `ToolBar`, `IToolBar`, `AbstractBar`, `Button`, `ToggleButton`, `CheckBox`, `DropDown`, `Slider` | Переиспользуемые панели и controls | Общая библиотека HTML controls с типизированными value/command contracts |
| `SplitPane`, `TabbedPane`, `BorderPane`, `GridPane`, `FlowPane`, `ScrollPane`, `ExpandablePane`, `ResponsivePane` | Layout/pane-композиция | Resizable docking layout: Nav/Palette, workspace tabs, Inspector и нижние dock panels |
| `Tree`, `TreeTable`, `TreePane`, `List`, `CheckList` | Иерархические и табличные навигационные controls | Station tree, driver/device/point hierarchy, selection model, lazy loading, filtering |
| `Table`, `BoundTable`, `TableBinding`, `PagedTable`, `PageNavigator` | Таблицы, binding и paging | Унифицированные таблицы Points/Alarms/History с server paging, sorting, filtering и quality |
| `Binding`, `ValueBinding` | Связь widget с Value; агентные связи указаны для Widget и Value | Типизированные AVIC bindings к Rust-owned object/point contracts; права и валидация на сервере |
| `TextEditor`, `TextEditorOptions`, `ColorCoding`, `KeyBindings` | Текстовый редактор, подсветка и клавиатурные настройки | Редакторы конфигурации/скриптов только для поддерживаемых AVIC форматов; редактор FBD — отдельный специализированный view |
| `Wizard`, `WizardHeader`, `WizardButtonMode` | Многошаговые процессы | Commissioning/setup wizards с проверкой каждого шага и безопасным rollback |
| `Bookmark*`, `Mru*`, `UserOptions`, `Options` | Пользовательские настройки, bookmarks и recent items | Персональные workspace preferences, избранное, недавние проекты/объекты |
| `Shape`, `Ellipse`, `Line`, `Path`, `Polygon`, `Rect`, `PxMedia`, `PxInclude` | Shape и PX media/include types | SVG scene graph, reusable symbols/templates и версионируемые assets |
| `DirectoryChooser`, `FileChooser`, `NFileChooser`, `FilePathBar`, `FilePreview`, `TreeView`, `ListView` | Файловые chooser и представления | Файловые операции только через scoped Rust Artifact/File API, без прямого доступа браузера к диску |
| `IHyperlinkShell`, `IActiveOrdShell`, `WidgetScheme` | Shell/navigation integration и widget naming scheme | Typed navigation intents, deep links на canonical AVIC object IDs, разрешение view через Registry |
| `FocusEvent`, `InputEvent`, `KeyEvent`, `MouseEvent`, `ScrollEvent`, `WindowEvent` | Набор UI event types | Единая event/focus/keyboard модель с предсказуемой очисткой подписок и обработчиков |

### Выводы для целостного интерфейса AVIC

1. **Единый View Host.** Любой объект дерева открывается через Registry в подходящем view; выбор объекта синхронизируется с Inspector, breadcrumb/path и контекстными командами.
2. **Общий Selection/Context model.** Один выбранный canonical object ID и его revision используются деревом, рабочей областью, Inspector и нижними панелями. Переключение вкладок не должно терять selection.
3. **Command Registry.** Меню, toolbar, контекстные меню, shortcuts и 3-dot actions ссылаются на одни command IDs. Видимость и исполнение проверяются отдельно; скрытая кнопка не заменяет RBAC.
4. **Docking layout.** Базовый каркас: верхнее меню/toolbar; слева две независимые области Nav и Palette; центр с вкладками; справа/снизу Inspector и нижний dock (Watch/Journal/Console/alarms). Разделители изменяют размеры мышью и сохраняют пользовательские настройки.
5. **Typed editors.** Inspector выбирает редактор по schema/type metadata; значения проходят client-side UX validation и обязательную серверную Rust validation с optimistic revision check.
6. **Server-driven tables.** Большие таблицы не загружаются целиком; paging/filter/sort исполняются через ограниченный Rust query API. В каждой точке отображаются value, status/quality, timestamp и revision там, где применимо.
7. **Safe file and hyperlink model.** Навигация использует canonical IDs и разрешённые intents; импорт/экспорт проходит через Rust API и аудит. Никаких произвольных browser filesystem/socket/process permissions.
8. **HTML5, не Swing/JavaFX.** Наличие `SwingWidget`, `FxWidget` и Java AWT permissions в Niagara отражает настольную Java-платформу Niagara 4. AVIC реализует собственные HTML5 controls; Java/Swing/JavaFX/Baja UI runtime не переносится.

### Особо важное замечание по безопасности

Манифест содержит `java.security.AllPermission` для Workbench, доступ к clipboard, environment, process exit, сокетам и локальному `macros.xml`. Это очень широкие полномочия доверенного настольного клиента Niagara. Они **не должны** копироваться в браузерный AVIC. Clipboard доступен только через явное действие пользователя; файлы — через scoped Artifact API; сеть — только через Rust gateway; опасные команды — с RBAC, подтверждением и audit.

### Границы доказательств

Манифест подтверждает наличие перечисленных типов и зависимостей, но не раскрывает их конкретную реализацию, внешний вид, поведение, event sequencing или внутренние API. Нельзя считать, что каждый объявленный тип активно используется в HTML Workbench или что AVIC уже реализовал его аналог.

### Приёмочные сценарии

- Перетащить/изменить ширину Nav и Palette независимо; переключить вкладки; закрыть и восстановить dock; проверить сохранение layout.
- Выбрать station/device/point в дереве: breadcrumb, workspace, Inspector и контекстное меню должны согласованно отражать один object ID и revision.
- Открыть меню и вызвать одну команду через меню, toolbar, context menu и shortcut: все пути используют один command ID и одинаковые RBAC/validation/audit проверки.
- Открыть Points/Alarms/History table: проверить server paging, sorting, filtering, quality, timestamps и отсутствие потери selection.
- Открыть Inspector для boolean/numeric/enum/time/secret типов: проверить schema-driven editor, masked secret, server validation и конфликт stale revision.
- Попробовать неразрешённый file/network/process доступ из UI extension: доступ должен быть невозможен; разрешённый импорт/экспорт идёт через Rust API.
- Закрыть view и проверить снятие realtime subscriptions и event handlers.



## Дополнение: Niagara `bajaux-ux` 4.7.110.32 — Open Web UI Architecture

Манифест `bajaux-ux` описывает открытый web UI architecture module. Он не объявляет собственных типов в `<types>`, но связывает клиентский слой с `bajaScript-ux`, `bajaux-rt`, web/network, control, graphics, alarms, history, queries и file/platform services.

### Что подтверждает манифест

| Элемент | Подтверждённый факт | Решение AVIC |
|---|---|---|
| `description="Open Web User Interface Architecture"` | Назначение модуля — открытая веб-архитектура UI | AVIC строит собственную HTML5/JavaScript component architecture, а не набор несвязанных экранов |
| `runtimeProfile="ux"` | Модуль относится к UX-профилю | Клиентская UI-среда отделена от Station Runtime и инженерных backend services |
| `bajaScript-ux` | Зависимость от JS extension layer | JS extensions используют стабильный версионированный AVIC API и registry |
| `bajaux-rt` | Зависимость от runtime-компонента Bajaux | UI/runtime contracts AVIC должны быть явно определены; это не основание переносить Niagara runtime |
| `history-rt`, `alarm-rt`, `chart-rt`, `query-rt`, `bql-rt` | Интеграция с историей, тревогами, графиками и запросами | Общие typed read/query/subscription APIs для History, Alarms, Trends и инженерных объектов |
| `gx-rt`, `control-rt`, `entityIo-rt`, `box-rt` | Интеграция с графикой, control и I/O моделью | SVG views и typed bindings поверх Rust-owned Point/Signal Runtime |
| `web-rt`, `net-rt`, `jetty-rt`, `fox-rt` | Web/network зависимости Niagara | Rust HTTPS/API gateway и ограниченные realtime channels; Jetty/FOX не переносить |
| `file-rt`, `platform-rt` | Интеграция с файлами и platform services | Scoped Artifact API и Rust platform/deployment services |
| `installation noRunningStation="true"` | Установка Niagara-модуля требует остановленной Station | Не копировать это ограничение; AVIC использует собственную версионированную процедуру обновления с проверкой и rollback |
| `<types/>` пуст | В этом манифесте нет объявленных типов | Не приписывать ему конкретные widgets, views или API, не подтверждённые исходниками |

### Целевая структура AVIC Web UI

1. **Component Registry:** регистрация компонентов и views по стабильным ID, версии API и поддерживаемым типам объектов.
2. **View Host:** единый lifecycle для открытия, активации, деактивации и закрытия view; очистка subscriptions и event handlers обязательна.
3. **Typed UI Contracts:** единые схемы для object identity, revisions, property metadata, quality, permissions и binding descriptors.
4. **Data Access Layer:** чтение, запросы и realtime subscriptions проходят через Rust API; UI не обращается к внутренним таблицам или C workers.
5. **Command Boundary:** все записи и инженерные операции идут через Rust Command Manager с RBAC, validation, audit и readback.
6. **Extension Boundary:** сторонний JS получает только явно выданные capabilities; лимитируются ресурсы, подписки и частота обновлений.
7. **Independent Station Runtime:** опубликованная Station работает без Engineering Workbench и без клиентского UX-пакета.

### Границы безопасности

Манифест повторяет широкие Niagara station/workbench Java permissions: filesystem logging, сетевые сокеты, system properties, environment, process exit, clipboard, AWT и управление потоками. Это описание доверенной Java/Niagara среды, а не безопасная модель для браузерного AVIC.

- Browser UI и JS extensions не получают произвольный filesystem, process, environment или raw socket доступ.
- Сетевой обмен идёт только через Rust gateway и разрешённые каналы.
- Files/artifacts доступны через scoped Rust APIs.
- C protocol workers изолированы; ими и их lifecycle управляет Rust Supervisor.
- Никакие Baja/Bajaux/Java/Jetty/FOX runtime dependencies не добавляются в AVIC.
- Python не добавляется в UI, runtime, build, tests или CI.

### Что манифест не доказывает

Манифест не содержит списка конкретных компонентов, API методов, event lifecycle, binding semantics, rendering rules или кода виджетов. Поэтому он подтверждает архитектурную роль и dependency envelope, но не поведение интерфейса. Для проверки реальной модели нужны исходники Bajaux UI components и рабочие сценарии Niagara.

### Приёмочные сценарии AVIC

- Зарегистрировать тестовый view для типа Point и открыть его из дерева через View Host.
- Переключить и закрыть view; проверить отмену всех subscriptions и обработчиков.
- Открыть typed properties и realtime value; проверить canonical object ID, revision, quality и permissions.
- Запустить read-only extension и попытаться выполнить невыданную write capability — операция должна быть отклонена сервером.
- Проверить, что запросы history/alarms/trends проходят через Rust API с paging/limits и проверкой доступа.
- Опубликовать Station artifact и запустить Station Runtime без Engineering Workbench.


## Дополнение: Niagara `workbench-wb` 4.7.110.32 — инженерная оболочка Workbench

Манифест `workbench-wb` описывает центральный Workbench module Niagara. В нём перечислены shell, views/editors, дерево навигации, path bar, palette/sidebar, property/slot sheets, field editors, connection/authentication handlers, managers, jobs, console, query builder, bookmarks, file tools, PX views и browser widgets. Это наиболее широкий из полученных манифестов Workbench.

### Функциональная карта Workbench → AVIC

| Niagara типы/группы | Подтверждённая роль по именам и агентам манифеста | Целевой компонент AVIC |
|---|---|---|
| `WbShell`, `WbPlugin`, `WbProfile`, `WbApplication`, `NiagaraWbShell`, `NiagaraWbWebShell` | Shell, плагины и профили Workbench | Единый HTML5 Workbench Shell, профили рабочего пространства и контролируемый Extension Registry |
| `WbView`, `WbViewBinding`, `WbComponentView`, `WbEditor`, `ViewTab`, `ViewTabbedPane` | Представления, редакторы и вкладки | View Registry + View Host; canonical object ID и revision общие для вкладки, дерева и Inspector |
| `NavTree`, `NavContainerView`, `NavSideBar`, `NavMenuAgent`, `PathBar` | Дерево и навигационный путь | Иерархическое дерево Project → Station → Network → Driver → Device → Points, breadcrumb и контекстные действия |
| `PaletteSideBar`, `PalettePane`, `WbTool`, `WbNavNodeTool`, `ToolsContainer` | Палитра и инструменты | Palette с типизированными объектами/символами и командами, доступными по контексту и правам |
| `PropertySheet`, `PropertySheetFE`, `PropertyEntry`, `SlotSheet`, `TypeSlotSheet` | Свойства и слоты объекта | Schema-driven Inspector и Metadata Inspector с dirty state, revision, read-only и server validation |
| `WbFieldEditor`, `FieldEditorBinding`, типизированные `BooleanFE`, `FloatFE`, `IntegerFE`, `EnumFE`, `PasswordFE`, `TimeFE`, `UnitFE`, `PermissionsFE` и другие | Редакторы значений по типу | Единая библиотека typed field editors, выбираемая по Rust schema; секреты маскируются, запись проверяется сервером |
| `ComponentTable`, `CollectionTable`, `MgrTable`, `LearnTable`, `TemplateTable`, `BqlTable` | Таблицы компонентов, коллекций, менеджеров и запросов | Унифицированные server-driven tables для points, devices, alarms, history, discovery и templates |
| `AbstractManager`, `FolderManager`, `ServiceManager`, `WbServiceManager` | Менеджеры инженерных ресурсов и сервисов | Типизированные AVIC managers с единым lifecycle команд, audit и состояниями операций |
| `StationCnxType`, `PlatformCnxType`, `DeviceCnxType`, `CnxHandler`, `FoxCnxHandler`, `HostCnxHandler` | Разные типы подключений и обработчики | AVIC Connection Manager: Station/Controller/Host targets, TLS/session, проверка доверия и явный статус подключения; FOX не переносить |
| `WbLoginPane`, `CredentialsManager`, `CredentialStoreFE`, `PasswordResetDialog`, auth response handlers | Вход, учётные данные и обработка аутентификации | Login/session UX, RBAC, безопасное хранилище секретов и смена пароля; никаких постоянных master/developer backdoors |
| `BookmarkManager`, `BookmarkTree`, `RecentList`, `Mru`-подобные функции | Избранное и недавние объекты | Персональные bookmarks/recent items, хранящие canonical IDs и проверяющие доступ при открытии |
| `BqlQueryBuilder`, filter editors, `TimeQueryBuilder`, `ExtentChooser` | Построение запросов и фильтров | Typed Query Builder для инженерных объектов, истории и тревог; Rust исполняет запрос с paging, лимитами и RBAC |
| `Console`, `ConsolePane`, `ConsoleBuffer`, `LoggerConfigurationTool` | Диагностика и логирование | Диагностическая консоль и журнал с RBAC, audit и ограниченными командами; не предоставлять произвольный shell/process execution |
| `JobBar`, `JobMonitorPane`, `WbJobService`, `TimeoutMeter` | Фоновые задачи и состояние выполнения | Job Manager с progress, cancellation, timeout, result/error и устойчивой идентичностью операции |
| `WizardView`, `MgrEditDialog`, `SaveAllDialog`, connection/config panes | Многошаговая настройка и подтверждения | Commissioning/configuration wizards с предварительной проверкой, явным подтверждением, rollback и audit |
| `WbPxView`, `WbPxMedia`, `PropertySheetToPdf`, `PdfCollectionTable` | PX views/media и экспорт | AVIC Page/Mnemoscheme Host, SVG assets и экспорт через Rust artifact service |
| `DirectoryList`, `DirTable`, `TextFileViewer`, `TextFileEditor`, `FileSearch`, `FileIndexer` | Файловые представления, поиск и редакторы | Scoped Artifact Browser/API; разрешённые форматы редактируются в UI, файловый доступ и публикация принадлежат Rust |
| `WebBrowserView`, `WebWidget`, browser implementations | Встроенное web-содержимое | Sandboxed Web View с allowlist origins, CSP и отдельными capabilities |
| `KioskProfile`, `BasicKioskProfile`, `HandheldKioskProfile`, web profiles | Профили интерфейса и ограниченные режимы | AVIC operator/published-page profiles с минимальным набором доступных действий и отдельной авторизацией |

### Обязательная целостная структура AVIC Workbench

1. **Shell:** верхнее меню и toolbar, рабочая область с вкладками, статус/задачи и общие диалоги.
2. **Левая колонка из двух независимых панелей:** Nav Tree и Palette; обе панели изменяют ширину независимо.
3. **Центральная область:** View Host открывает представление по типу выбранного объекта и сохраняет контекст вкладки.
4. **Inspector:** свойства и metadata выбранного canonical object ID; смена вкладки/выбора не должна приводить к рассинхронизации.
5. **Нижний dock:** Watch, Journal, Console, Jobs, Alarms/Events и другие панели по контексту.
6. **Connection Manager:** отдельные подключения к Station, Controller и Host; credential handling не смешивается с UI preferences.
7. **Command Registry:** menu, toolbar, context menu, keyboard shortcut и 3-dot menu вызывают одну команду по одному ID. RBAC проверяется на сервере независимо от видимости команды.
8. **Managers и Wizards:** Discovery, Drivers, Devices, Points, Templates, Services, Users и Licensing должны быть полноценными рабочими представлениями, а не статическими пунктами меню.
9. **Published runtime:** операторские страницы и Station Runtime отделены от инженерного Workbench и продолжают работать без него.

### Безопасность: что не переносим

Манифест Workbench содержит `java.security.AllPermission`, доступ к station/user filesystem, широким socket ranges, environment, process exit, clipboard, AWT, management APIs, потокам и session identity mutation. Это доверенная Java desktop среда Niagara, а не шаблон для AVIC.

- Browser UI не получает произвольный доступ к файловой системе, процессам, environment или raw sockets.
- Никаких прямых UI → C worker вызовов; lifecycle, leases и fencing остаются под Rust Supervisor.
- Station/Controller команды проходят Rust Command Manager, RBAC, validation, audit и readback.
- Credentials и лицензии хранятся/проверяются отдельными Rust security services; секреты не попадают в обычные properties, logs или browser storage.
- Console не становится системной оболочкой; WebWidget работает в sandbox; file tools используют scoped Artifact API.
- Niagara Java/Baja/FOX/Jetty/Swing/JavaFX runtime и proprietary code не переносятся.
- Python не добавляется в продукт, UI, runtime, build, tests или CI.

### Границы доказательств

Манифест подтверждает существование типов, групп функций, dependency graph и ряда agent bindings/permission requirements. Он не раскрывает полный UX, внутренние методы, алгоритмы, протоколы подключения, формат файлов, поведение менеджеров или качество реализации. Перечисленные AVIC-компоненты являются целевыми архитектурными соответствиями, а не утверждением об их готовности.

### Сквозные критерии приёмки

- Открыть Station, Network, Driver, Device и Point из дерева; проверить breadcrumb, вкладку, Inspector и context menu на одном canonical ID/revision.
- Открыть несколько views, переключить и закрыть их; проверить сохранение контекста и освобождение subscriptions/resources.
- Изменить numeric/boolean/enum/time/secret property; проверить dirty state, validation, RBAC, optimistic revision conflict, audit и подтверждённый readback.
- Выполнить одну команду из menu, toolbar, context menu и shortcut; доказать общий command ID и одинаковую серверную проверку.
- Запустить manager/wizard job; проверить progress, cancellation, timeout, error и rollback.
- Выполнить query с фильтрами и временным диапазоном; проверить paging, limits и отсутствие утечки запрещённых объектов.
- Подключиться к Station и Controller с корректными credentials; проверить TLS/session, отказ неверных данных и отсутствие обходного доступа.
- Открыть published page в operator profile; убедиться, что Engineering Workbench не требуется.
- Проверить запрет filesystem/process/raw socket доступа из browser extension и embedded WebWidget.

### Переход от изучения манифестов к проверке реализации

Полученные манифесты `hx-wb`, `html-wb`, `gx-rt`, `gx-wb`, `gx-ux`, `bajaScript-ux`, `bajaui-wb`, `bajaux-ux` и `workbench-wb` дают достаточную функциональную карту для следующего этапа. Дальнейший прогресс не должен измеряться количеством изученных XML.

Следующий этап — аудит текущего AVIC Workbench branch: реальные handlers и DOM для Nav/Palette/Shell/View tabs/Inspector/menus, Rust API contracts, тесты и запуск UI. Каждая строка Niagara 5 ↔ AVIC matrix получает readiness только по проверенному коду, тестам и сквозному пользовательскому сценарию. Непроверенные функции остаются «не оценены».
