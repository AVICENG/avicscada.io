# Niagara Manager / Learn / Edit — подробный Java API audit

Исходный модуль: `workbench-wb.jar`, Niagara 4.7.110.32. Проверены `javap -p` сигнатуры основных manager classes и их отношений. Это контракт для Rust/HTML-порта.

## Модель и контроллер

### `MgrModel`
Поля: `MgrColumn[] cols`, `MgrColumn[] editable`, `BMgrTable table`. API:
- `init()`, `getTable()`, `getColumns/setColumns`, `getColumnCount/getColumn`, `getEditableColumns`, `columnsModified()`;
- `getEditableTagColumns(namespace)`;
- `makePane/makeTable/makeTableTitle/initTable`;
- `getMaxNewInstances/getNewTypes/getBaseNewType/toType/newInstance`;
- `addInstances(MgrEditRow[], Context)`;
- `makeColumns/appendMixInColumns`;
- `load(BComponent)`, `getIncludeTypes/accept/getSubscribeDepth`.

### `MgrController`
Командные состояния не статичны: controller создаёт команды и пересчитывает доступность по текущим выделениям и mode. API подтверждает:
- command sets: base, tag, template;
- actions: New, Edit, LearnMode, TagMode, TemplateMode, Discover, Cancel, Add, Match, QuickAdd, QuickMatch, TagIt, Deploy;
- UI surfaces: menu bar, toolbar, action bar, popup, Learn popup;
- `updateCommands()`, `checkMatch`, `checkTag`, `getSelectedComponents`, selected rows для Objects/Learn;
- отдельные popup/options menus для Manager table, Learn tree-table, Template tree-table;
- отдельные handlers double-click/drop;
- режимы `doLearnMode`, `doTagMode`, `doTemplateMode`;
- отдельные command handlers `doDiscover`, `doCancel`, `doNew`, `doEdit`, `doAdd`, `doMatch`, `doTagIt`, `doDeploy`.

В HTML-порте доступность кнопки определяется текущим typed model, выбранными row IDs, правами и режимом. Список кнопок сам по себе не является источником полномочий.

## Learn

`MgrLearn` — асинхронный источник discovery rows:
- держит `BLearnTable`, job bar, `BJob`, columns, roots и jobComplete;
- API: `updateTable/updateColumns`, `getRootCount/getRoot/getRoots/updateRoots`, `makePane/makeTable/makeJobBar`;
- tree semantics: `isDepthExpandable`, `isGroup`, `hasChildren`, `getChildren`, `getIcon`;
- existing-object semantics: `getExisting`, `isExisting`, `isMatchable`;
- job lifecycle: `getJob/setJob(BJob)/setJob(BOrd)/jobComplete`;
- conversion: abstract `toTypes(discovery)` and `toRow(discovery, MgrEditRow)`.

Learn не равен обнаружению BACnet устройства: это общий Niagara Manager Learn framework, который выдаёт дерево discovery entries и отображает отдельный job status. Конкретный драйвер/протокол предоставляет собственные discovery semantics.

## Template

`MgrTemplate` имеет отдельные roots/columns/table и API `updateTemplateTable(Type,Object[])`, `learnSelected()`, tree methods, `getExisting/isExisting/isTaggable`, `toTypes/toRow`. Его нельзя сливать с Learn; Template может иметь свои правила сопоставления/добавления и собственную tree model.

## Tag Dictionary

`MgrTagDictionary` держит TagDictionaryService, TagDictionaryPane, namespace, tag filter, выбранные objects и новые Entity prototypes. API: `getNamespace/setNamespace`, `getTagFilter/setTagFilter`, `isTaggable(TagInfo/TagGroupInfo,Entity)`, `isExisting`, `getNewEntityPrototypes`, `doTagIt`, `setMarkerTags`, `setValueAndMarkerTags`, `makeTagColumns`. Это отдельная модель семантических tags/entities, не простой checkbox в Manager.

## Edit transaction

`MgrEdit` режимы: DEFAULT, ADD, EDIT, MATCH, NEW. Модель держит manager, title, columns, rows, selectAll. API:
- `addRow` из существующего component, discovery object + допустимые types, или другого edit row;
- `makeRow`, `remove`, `checkTargetNames`, `getUniqueName`, `isNameUnique`;
- `getTypeIntersection(rows)` — только общие допустимые типы для множественного выделения;
- `validate(rows/row)`, `prompt`, `invoke`, `commit`, `isReadonly`.

`MgrEditRow` хранит target component, discovery object, tag definition, available type list, name/type columns, typed cell values и user-defined name. API: `setName/setType`, `getCell/setCell`, `loadCells/saveCells`, `commit(Context)`. Поэтому изменения должны быть draft-only до явного commit, с серверной валидацией и проверкой revision.

## Columns

`MgrColumn` — не просто поле таблицы: display name, flags EDITABLE/UNSEEN/READONLY, optional icon, `get`, sort key, display string, renderer, cell validity, typed load/save, editor conversion to/from Workbench editor and field editor. AVIC field editor descriptor должен передавать kind, type, readonly/editable, unseen, validation, units, options, current value and revision.

## Manager state persistence

`MgrState` кэширует состояние по key, отдельно сохраняет:
- active Learn/Tag/Template modes;
- namespace, last save ORD, tag filter;
- видимость/состояние колонок Objects, Learn, Tags, Templates через BitSet;
- state by type and by ORD;
- restore/save for DynamicTableModel и DynamicTreeTableModel.

`FolderModel/FolderController/FolderState` расширяют Manager: folder type, All Descendants mode, New Folder command, selection без folders, отдельное сохранение/восстановление folder mode.

## AVIC implementation mapping

- `createNiagaraManagerController`: отдельные panes, server-supplied commands, selection, paging, job status, revision.
- `createNiagaraManagerEditSession`: typed draft rows, validate, add/remove, commit/cancel.
- `renderNiagaraFieldEditor` / `createNiagaraPropertyForm`: typed fields and readonly/required/units/options.
- `createNiagaraWizard`: step state, back/next/finish/cancel.
- Все manager операции используют injected Station request adapter. Нет endpoint — операция завершится ошибкой, а не имитацией успеха.

## Незакрытые детали

Полная эквивалентность требует bytecode body audit для каждого конкретного driver Manager subclass, всех concrete `MgrLearn` и `MgrTemplate` implementations, tag dictionary service transaction, folder manager, icon/renderer behavior, transfer/drag rules, exact keyboard and menu command states, а также реальных Rust Station APIs. Текущий код — крупный перенос общего framework, не 100% порт всех специализированных manager subclasses.
