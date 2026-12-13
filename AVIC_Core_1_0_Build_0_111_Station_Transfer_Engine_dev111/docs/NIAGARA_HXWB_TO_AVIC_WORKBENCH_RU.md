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
