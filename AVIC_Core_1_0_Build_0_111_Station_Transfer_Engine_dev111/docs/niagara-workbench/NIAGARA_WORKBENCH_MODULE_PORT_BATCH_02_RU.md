# Niagara Workbench — крупный пакет переноса №2

Источник: предоставленный `niagara2.zip`, Niagara 4.7.110.32. Проверены class inventories JAR и сигнатуры ключевых классов через `javap -p`. Переносится контракт поведения, не Java runtime. В AVIC остаются Rust + HTML/CSS/JavaScript.

## Масштаб инвентаризации модулей

| Архив | Классов верхнего уровня | UI/Workbench-классов по именам |
|---|---:|---:|
| `workbench-wb.jar` | 477 | 314 |
| `bajaui-wb.jar` | 529 | 204 |
| `hx-wb.jar` | 108 | 58 |
| `platform-wb.jar` | 101 | 49 |
| `app-wb.jar` | 1 | 1 |

Это inventory-подсчёт классов, имена которых относятся к UI/Workbench, а не процент готового переноса. Внутренние и вложенные классы увеличивают общий размер архива; каждый класс требует классификации и проверки поведения.

## Manager subsystem — контракт из Java API

### `BAbstractManager`
Базовый manager view реализует `BWbComponentView` и `BIExportableTableView`. Держит отдельные модели/контроллеры для Objects, Learn, Tag Dictionary, Templates; две splitter-панели и состояния редактирования. В API: `makeModel`, `makeController`, `makeLearn`, `makeTagDictionary`, `makeTemplate`, `updateContent`, `getExportTable`, `setMgrEditState`, `saveState/restoreState`, обработка component events и отдельные actions переключения секций.

### `BMgrTable`
Наследует component table; имеет Manager Model, Folder Model, Component Table Model, Dynamic Table Model, include Type[] и subscription map. В API: `reload`, разрешение flat/deep component sets, подписка на компоненты, перестройка columns, component events и transfer/drop. Значит manager table должна быть динамической и подписанной на изменения Station, а не статическим HTML-списком.

### `BLearnTable`
Наследует `BTreeTable`; содержит `MgrLearn`, dynamic tree-table model, собственную модель узлов. API: selected object(s), object-at-row, drag start, обновление колонок, обновление иконок, сортировка узлов. Learn — дерево-таблица с выбором/drag, а не обычная таблица обнаружения.

### `BTemplateTable`
Также tree-table, отдельная Template tree model, собственная сортировка, icon state, selected object(s) и drag start. Template нельзя объединять с Learn: отдельный менеджер и модель.

### `BMgrEditDialog`
Диалог редактирования со своим edit model, таблицей, динамическим input pane и набором typed inputs. Контракт включает синхронизацию input pane, загрузку/сохранение строк, удаление дублей, type changes, проверку имён, проверку изменения selection, клавиатурные действия и OK/Cancel lifecycle. В AVIC это транзакционная форма с валидацией и commit/cancel, не просто форма полей.

## Общие таблицы и tree-table

- `BComponentTable`: компонентная таблица, связана с target container и component view, имеет selection/controller/renderer и attach lifecycle.
- `BBqlTable`: отдельная таблица результата BQL с query model, columns, selection и controller.
- `BTable` / `DynamicTableModel`: модель таблицы, selection, сортировка, renderer, header renderer, controller.
- `BTreeTable`: tree-table с TreeTableModel/Node/Selection/Controller/CellRenderer/HeaderRenderer. Используется в Learn и Template.
- `BPagedTable` + `PagedTableModel` + `PagedController` + `BPageNavigator`: серверная/модельная постраничная выдача. Клиент должен запрашивать страницы по offset/limit, не загружать весь Station в DOM.

## Platform file and navigation UI

- `BDirectoryTree`: дерево каталогов; `BFileChooserPane`, `BFileChooserListView`, `BFileChooserDialog`: file chooser с отдельными tree/list panes.
- `BFilePathBar`: path/ORD navigation bar.
- `BTreeView`, `BListView`, `BFilePreview`, `PreviewRenderer`: файловая навигация, list selection и preview.
- `BSessionNavNodeMenuAgent`: session-specific context menu для navigation nodes.
- `BCommandDialog`, `DialogCommand`, `BStringPromptDialog`, `BInputStreamPane`, `BTextOutputPane`: typed command/dialog flows, stream input/output.
- `BEditorWindow`: отдельное окно редактора; отдельная lifecycle оболочка.

## Job / Wizard / Composite editor

- `BJobMonitorPane` и `BJobServiceManager`: задачи имеют running/success/failure, мониторинг и отдельный service manager; это отдельный поток activity, не console text.
- `BWizardView`: wizard model, последовательные шаги, content/header/footer panes, Back/Next/Finish/Cancel команды с отдельными enabled/visible/default состояниями, error handling, load/save lifecycle.
- `BCompositeEditor`: редактор composite slots; операции add/remove/rename/reorder/reverse/move up/down и проверки соответствия link/slot. Это структурный редактор, не общий текстовый editor.

## Browser / HX / Bajaux UI

- `BWebBrowserView`: отдельный view с updateUrl/title/status/progress, running indicator, history append/back/forward, tab ORD synchronization, errors, find/findNext/findPrev и toolbar commands. Web navigation state синхронизируется с Workbench tab.
- `BHxNavContainerView`, `BHxPathBar`, `javax.baja.hx.tree.Tree/TreeModel/TreeNode/TreeRenderer`: HX web navigation stack and tree renderer.
- `BHxCollectionTable`, `BTableView`, `CompTableViewModel`: HX table views and component table model.
- `BHxPxView`, `BHxHtmlPxView`, `BHxPxStandardPane`, `BHxPxSplitPane`, `BHxPxTabbedPane`, `BHxPxToolbar`: HTML/PX view and pane widget families.
- `BTextEditor`, `BTextEditorPane`, `UndoManager`, editor commands TabForward/TabBack: text editing, undo and keyboard semantics.

## Реализованный код в этом пакете

Новые HTML/JS modules:
- `niagara-shell-runtime.js`: command registry, disabled-by-default unbound commands, view tab sessions, dirty state, close lifecycle, ORD history, command enablement, console command input/history, activity tracking.
- `niagara-workbench-views.js`: typed view/editor registries; Station-owned view session open/save/close; generic typed table and paging; Manager panes (Objects/Learn/Tags/Templates); Learn tree selection; Wizard state machine; file list/preview adapter.
- `niagara-tree-model.js`: отдельные Navigator и Palette models, lazy child loading, independent open roots/palettes, selection, commands and preview metadata.
- CSS: Workbench tabs, manager/tree-table/file-list/prompt presentation.
- `niagara-workbench.js`: exports integration entry points for Rust Station request adapter and typed view registry.

## Runtime/API boundary — intentionally not faked

No Rust Station endpoints were found/confirmed in this batch for these new manager/view calls. Therefore the view registry requires an explicitly registered `setStationRequest(handler)`. Without that handler, operations fail closed with “Rust Station view endpoint has not been registered”. The UI does not invent manager rows, fake Learn discovery, or simulate a successful save. The canonical model, revisions, permissions, and persistence remain Rust-owned.

## Remaining work to reach faithful parity

1. Inspect bytecode bodies for the remaining Manager internals (`MgrModel`, `MgrController`, `MgrLearn`, `MgrTemplate`, `MgrTagDictionary`, `MgrEdit`, folder model) and mirror their transitions.
2. Recover actual view/editor registration and palette registries from module XML and class bytecode; populate type registry from Station manifests.
3. Port the full command catalog and each command's enablement/state contract; keep unbound operations disabled.
4. Extract and package the supplied Niagara icon resources as exact source assets, then compare actual screenshots/metrics.
5. Connect typed APIs in Rust and verify Station session, permissions, revision conflict, paging, learn/commit, dirty close, save and recovery.
6. Visual regression against the supplied Workbench at the same window size and scaling.

No claim of 100% parity is made until those steps and end-to-end checks pass.
