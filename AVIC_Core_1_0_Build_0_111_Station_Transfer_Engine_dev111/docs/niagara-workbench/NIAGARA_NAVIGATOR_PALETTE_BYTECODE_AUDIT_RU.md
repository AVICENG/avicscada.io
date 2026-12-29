# Niagara Workbench: Navigator / Palette bytecode audit

Источник: `niagara2.zip`, Niagara 4.7.110.32. Проверка выполнена по `workbench-wb.jar`, `bajaui-wb.jar`, `hx-wb.jar` через таблицы классов, `javap -p` и `javap -c -p`. Это контракт переноса, не копия Java runtime.

## Подтверждённая структура

### Navigator — отдельный sidebar

Класс: `com.tridium.workbench.sidebars.BNavSideBar`, наследует `javax.baja.workbench.sidebar.BWbSideBar`.

Поля и зависимости из байткода:
- `BEdgePane content`, `BTreePane treePane`;
- `BListDropDown openTrees` и собственная `NavListModel`;
- `BNavTree tree`, `BINavNode root`;
- map открытых деревьев `HashMap<NavWrapper, NavTreeModel>`;
- отдельные команды `NewTree`, `SyncTree`, `Close`, `RefreshCommand`, `GoIntoCommand`, `Details`;
- tree включается в multiple-selection и получает отдельный `BNavSideBar.Controller`.

Подтверждённые операции: `started`, `stopped`, `activeViewChanged`, `goInto(BINavNode)`, `syncTree()`, `syncTree(boolean)`, `doUpdateTree()`, `getTree()`, `loadNavTrees()`, `getOptions()`, `getGoInto()`. Navigator хранит переключаемые открытые navigation roots, а не одну декоративную папку.

### Palette — второй независимый sidebar

Класс: `com.tridium.workbench.sidebars.BPaletteSideBar`, также наследует `BWbSideBar`; это не вкладка Navigator.

Подтверждённые поля:
- `BListDropDown openPals` — выбор открытой Palette;
- `BNavTree tree` и `BTreePane treePane`;
- `BSplitPane splitPane` и `BEdgePane content`;
- `BComponentPreviewWidget prevWid` и `ComponentPreview compPrev`;
- `HashMap<String, NavTreeModel> hash`;
- действия `updateTree`, `treeSelectionModified`, topic `previewToggled`.

Подтверждённые операции: `doUpdateTree()`, `doTreeSelectionModified()`, `getOptions()`, `loadPalettes()`, `sort()`, `getNavTree()`, `firePreviewToggled(BBoolean)`. В Palette присутствуют выбор palette, дерево типов, сортировка, выбор элемента и отдельный preview pane.

### Palette content/table

Класс: `com.tridium.workbench.util.BPalettePane`:
- поле поиска `BTextField searchField`;
- массивы `items` и `currentItems`;
- `BPalettePane.Model tableModel` и `BTable table`;
- действия `updateTable` и `searchKeyEvent`;
- операции `doUpdateTable()`, `doSearchKeyEvent(BKeyEvent)`, `getTableSelection()`, `getFileSelection()`.

Это отдельный вариант Palette content с поиском и табличной моделью; его нельзя подменять одной строкой фильтра без модели/выбора.

## Навигационная модель

### `BNavTree`
Наследует `javax.baja.ui.tree.BTree`, реализует `NavListener`. Поддерживает:
- конструкторы от `NavTreeModel` и `BINavNode`;
- одиночные/множественные выбранные объекты и родителя выделения;
- readonly;
- `expandToOrd`, `expandToNavNode`, `setExpanded`;
- события навигации;
- transfer envelope, insert/remove transfer, duplicate/delete/rename;
- drag-over/drop.

### `NavTreeModel`, `DefaultNavTreeModel`, `NavTreeNode`
- `NavTreeModel` ведёт ORD → node map, принимает nav events added/removed/renamed/reordered/replaced и создаёт узлы.
- `DefaultNavTreeModel` хранит root `NavTreeNode` и root visibility.
- `NavTreeNode` хранит исходный `BINavNode`, ORD, source display text/icon, lazy children; методы `buildChildren`, `expanded`, `refresh`, `resetSession`.
- `NavTreeNodeRenderer` отдельно определяет foreground/icon/background/selection colors.
- `NavTreeController` обрабатывает select, mouse, keyboard, popup, double-click, viewport pulse и focus.

## Перенос в AVIC

1. Rust остаётся владельцем канонических Project/Station/Network/Device/Point данных, revisions и capabilities. Браузер не создаёт фиктивные узлы.
2. HTML Navigator должен принимать страницы реальных typed nodes, поддерживать раскрытие, множественное выделение, refresh/sync/go-into, keyboard, context menu и drag/drop только для разрешённых capabilities.
3. HTML Palette — независимая модель зарегистрированных Niagara-derived types: список открытых Palette, сортировка, поиск, выбор, preview, затем drag/open только при подтверждённой совместимости целевого редактора.
4. Команды не должны отображаться как работающие, если Rust endpoint/authorization contract отсутствует.
5. Нужны source-backed icon resources и визуальная сверка размеров/состояний с оригиналом.

## Текущая граница

В архиве находятся скомпилированные `.class` внутри JAR, не исходные `.java`. Для классов без исходного текста восстанавливается поведение по байткоду и метаданным. Нельзя заявлять дословное восстановление комментариев или исходного форматирования Java. Ветка AVIC содержит только Rust + HTML/CSS/JavaScript и не включает JVM.
