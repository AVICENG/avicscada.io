# AVIC — единая точка, FBD и мнемосхема: Cross-Reference ADR

Дата: 2026-12-07  
Статус: **IMPLEMENTATION CONTRACT / NOT IMPLEMENTED**  
Область: Rust Engineering Core, Station Model, Rust Station Runtime, HTML5 Workbench, Graphics Runtime.

## 1. Решение

В AVIC существует ровно одна каноническая идентичность точки (Point ID) в пределах Station. FBD и мнемосхема не создают копии точки и не владеют её физическим/вычисленным значением. Они содержат типизированные ссылки на каноническую точку и собственные представления её использования.

Навигация должна быть двусторонней:

- Point Tree → все FBD-входы, FBD-выходы, страницы и блоки, где используется точка;
- FBD input port → исходная точка Station, её Device/Driver/Network и протокольная привязка;
- FBD output port → опубликованная вычисленная точка Station;
- Point Tree → все Graphic Pages / symbols / properties, где точка отображается;
- Graphic binding → каноническая точка и, через неё, источник/вычисление;
- Point → Cross References / Relations показывает полный список зависимостей.

Переход по ссылке открывает исходный объект в соответствующем редакторе и выделяет порт, символ или binding. Он не меняет конфигурацию.

## 2. Владение и размещение в дереве

Канонический владелец Point — Station Model / Rust Engineering Core. Дерево — read-only проекция этой модели и её отношений.

Целевая структура:

```text
Project
└── Application
    └── Station
        ├── Networks
        │   └── Network / Driver / Device / Physical Points
        ├── Points
        │   ├── Physical       (по необходимости — ссылка/фильтр на Device points)
        │   ├── Virtual
        │   └── FBD Derived
        ├── FBD
        │   ├── Pages
        │   ├── Blocks
        │   └── Connections
        └── Graphics
            ├── Pages
            ├── Symbols
            └── Bindings
```

Одна физическая точка не дублируется как второй Point под FBD или Graphics. Если в разных ветках нужна видимость той же точки, дерево показывает ссылку/виртуальный навигационный узел с тем же Point ID, а не новый объект.

Для приложения с несколькими Station FBD graph и Graphics documents должны иметь явный Station ownership. Запрещено определять принадлежность по эвристике «в приложении ровно одна Station». До появления явной связи API не должен притворяться, что multi-station ownership разрешён.

## 3. Типизированные отношения FBD ↔ Point

### 3.1 Вход FBD из Station Point

Вход блока получает явную конфигурационную ссылку:

- `station_id`
- `point_id`
- `block_id`
- `port_id`
- `binding_id`
- ожидаемый scalar type / unit contract
- read direction и policy качества.

Связь должна валидироваться Rust Engineering Core: точка и блок принадлежат той же Station/Generation, порт существует и является Input, тип и единицы совместимы. Запрещено связывать точку по display name, protocol address или индексу массива.

Runtime получает значение из canonical Point/Signal Runtime. Browser не передаёт значения в production FBD input и не становится источником сигналов.

### 3.2 Выход FBD в вычисленную точку

FBD output публикуется в Station Point с устойчивым Point ID. Связь содержит `block_id` и `port_id`; Point owner/derived provenance указывает на источник вычисления.

- Значение публикует только Rust Station Runtime.
- C Worker не может публиковать в FBD-derived Point.
- Внешняя команда на физическое оборудование не следует автоматически из output binding.
- Если выход должен управлять физическим объектом, он создаёт typed command request, проходящий LEASE → ARB → VALID Command Engine, а обратная связь остаётся отдельной физической точкой.

### 3.3 Страницы FBD

Страницы являются представлениями канонического Station graph. `block_ids` определяют визуальное размещение, но не создают отдельные графы или независимые execution domains. Cross-reference ведёт к странице, где блок размещён; межстраничные связи сохраняют реальные source/target block/port IDs.

## 4. Типизированные отношения Graphics ↔ Point

Каждый Graphic Binding содержит:

- `binding_id`, `document_id`, `page_id`, `element_id`;
- `point_id` как стабильную ссылку на Station Point;
- целевое свойство: `text`, `value`, `color`, `visible`, `rotation`, `animation`, `image`, `status`, `tooltip`;
- типизированный converter / formatter / spectrum map;
- degrade behavior и правила качества;
- версию схемы binding.

Перетаскивание точки из дерева на символ открывает привязку к свойству. Workbench предлагает типичный target по типу символа (например, Boolean feedback вентилятора → status/animation), но сохраняет выбор инженера и показывает итоговую конфигурацию до commit.

Для одной точки допускается несколько bindings: например, температура одновременно отображается текстом, задаёт цвет и участвует в тренде. Это несколько ссылок на один Point ID, а не несколько точек.

Graphics Runtime читает значения через canonical Point/Signal Runtime. Он не исполняет FBD и не пишет в C Worker. Setpoint/Action widgets создают отдельный command request и проходят серверную авторизацию, RBAC, lease, arbitration, interlock и audit.

## 5. Cross-Reference API

Нужен отдельный read-only endpoint, например:

`GET /api/v1/projects/{project_id}/applications/{application_id}/stations/{station_id}/points/{point_id}/references`

Ответ должен быть получен из одного согласованного Project + Station + Graphics snapshot и включать revisions:

- Point identity, owner, type/unit, direction/access;
- `fbd_inputs[]`: binding ID, page ID, block ID, port ID, block type;
- `fbd_outputs[]`: output binding, page ID, block ID, port ID;
- `graphics_bindings[]`: document/page/element/property/binding IDs;
- `command_references[]` и `history_references[]`, когда эти модели будут подключены;
- project/application/station/graphics revisions и active Artifact ID/Generation, если runtime overlay запрашивается отдельно.

Отдельный endpoint/запрос по FBD port должен возвращать связанный Point ID и breadcrumbs. Клиент не может прислать произвольный Point ID и получить runtime value без project grant, station scope и проверки принадлежности.

Разрешения разделяются: `engineering.point.read`, `engineering.fbd.read`, `engineering.graphics.read`, а runtime values дополнительно требуют runtime-read scope. Все endpoints проходят trusted Rust HTTP host authentication middleware.

## 6. UX Workbench

### Выбор Point в дереве

Property Sheet показывает вкладки:

- General — идентичность, тип, единицы, направление, владелец;
- Source — Network / Driver / Device / protocol binding либо FBD block/port;
- Runtime — value, quality, timestamp, sequence, Generation (только из Runtime API);
- Cross References — FBD Inputs, FBD Outputs, Graphics, History, Commands.

В Cross References двойной клик открывает целевую страницу/редактор и выделяет точный объект.

### Выбор FBD блока или порта

Контекстное меню порта:

- Go to Source Point;
- Go to Published Point;
- Show Point References;
- Add to Watch List.

В Property Sheet порта показываются binding ID, Point ID, type/unit, quality policy и происхождение. Входной порт без binding отмечается как unbound; его нельзя скрывать или заменять константой автоматически.

### Раздел Graphics

В Station Tree появляется Graphics с документами и страницами. Выбор страницы открывает HTML5 Graphics Editor. Palette содержит SVG symbols/templates; Nav/Points browser остаётся доступен рядом с холстом.

Drag Point → Symbol создаёт binding wizard. Обратный переход по binding открывает Point Property Sheet. На символе показываются quality/freshness отдельно от значения; потеря связи не должна оставлять зелёную анимацию «работает».

## 7. Изменение и удаление объектов

- Rename меняет display name, но не Point ID и не bindings.
- Перемещение FBD block между страницами не меняет Block ID, Port ID, Point ID или связи.
- Удаление Point с активными FBD/Graphics/History/Command references блокируется либо требует явного транзакционного удаления/перепривязки с показом всех зависимостей.
- Удаление FBD block с опубликованной точкой требует явного решения: удалить derived Point, сохранить его как orphaned/faulted configuration или перепривязать к другому output. Автоматически не переназначать.
- Копирование страницы/блока создаёт новые IDs и требует явной политики для внешних Point references: сохранить ссылку, запросить переназначение или отменить.
- Все изменения выполняются typed Rust Engineering Commands с revision compare-and-swap, validation и audit. Browser локально редактирует draft, но не является источником истины.

## 8. Runtime и Generation

Point bindings, FBD graph, Graphics bindings и их версии должны входить в один согласованный Station Artifact либо в подписанные manifest, жёстко связанные одним Artifact ID и Generation.

Deployment: Stage → Verify → Activate. Нельзя активировать новый FBD graph со старым Point binding или новую мнемосхему с несовместимой Station schema. При смене Generation старые runtime values и ссылки с предыдущей Generation помечаются stale/fenced.

## 9. Текущая проверенная база и фактические пробелы

На HEAD `2fb469506ae882ab93318fcb3fdfbe5bc3850ae2` подтверждено чтением исходников:

- Rust Station Model содержит Point и владельцев Physical / Virtual / FbdDerived.
- FbdDerived содержит `application_id`, `block_id`, `port_id`.
- Rust Tree projection показывает Station Points → Virtual / FBD Derived и FBD → Pages / Blocks / Connections.
- Physical points размещаются под Device.
- FBD pages содержат `block_ids` как presentation membership.
- HTML5 PR #203 пока показывает read-only tree и Driver Interface; полноценные FBD editor, Graphics editor и cross-reference navigation отсутствуют.
- В текущем Project model FBD graph/pages принадлежат Application, а не явно Station. В этом PR удалена эвристика reparenting при одной Station: FBD остаётся под Application, пока не появится persisted Station-scoped FBD resource. Это намеренное fail-safe поведение, а не финальная UX-структура.
- В текущем Rust Station Point Model есть FbdDerived provenance, но не обнаружен законченный persisted typed contract для входных FBD point bindings.
- DEV98 graphics binding specification использует стабильный Core Point ID, однако существующий graphics path не подключён к новому Rust Station/HTML5 Workbench API.
- Текущий Rust HTML5 Tree consumer не имеет Cross-Reference API и не должен выводить FBD/Graphics links по догадке.

Эти пробелы нельзя закрывать UI mock data или legacy Python endpoints.

## 10. Этапы реализации и критерии приёмки

1. **Model unification:** явно закрепить FBD graph/pages и Graphics documents за Station; убрать эвристику single-Station reparenting.
2. **FBD input binding:** persisted typed Point↔InputPort binding, validator, compiler/IR inclusion, Runtime subscription; tests на type/unit/ownership/generation mismatch.
3. **FBD output publication:** PointOwner FbdDerived и Runtime output binding согласованы одной транзакцией; tests на orphan/rebind/redeploy.
4. **Graphics model:** Station-scoped documents/pages/elements/bindings с Point ID; Rust validation и same-Generation constraints.
5. **Cross-Reference service/API:** согласованный snapshot, typed response, RBAC, pagination/limits, stale-revision handling.
6. **HTML5 Workbench:** Point Property Sheet/Cross References, Go To FBD port, Go To Graphic element, drag-and-drop binding wizard.
7. **Online acceptance:** real Rust Station Runtime values → FBD inputs/outputs → Point Runtime → Graphics evaluator; GOOD/BAD/STALE/COMM_LOST; Generation restart/fencing; browser E2E on Windows/Linux.

До прохождения этих gates функция не маркируется READY. Python не является частью целевой архитектуры, UI backend или runtime path.


## 11. Первый кодовый guardrail (PR #204)

В `station_tree_api.rs` удалён автоматический перенос Application-owned FBD folder под единственную Station. Тест `application_scoped_fbd_is_not_misrepresented_as_station_owned` теперь проверяет оба условия: FBD не появляется среди Station children и остаётся среди Application children. Это предотвращает ложную принадлежность FBD при текущей схеме данных. Изменение не реализует Station-scoped FBD и не закрывает cross-reference workflow; это корректировка дерева до миграции модели.

Проверка: исходник и тест изменены в commit `de12f72faef2c9773d723e58e2ce5f991cb21c0e`. CI для этого commit на момент записи ещё не вернул runs; локальная сборка здесь не выполнялась. Не считать тест подтверждённо пройденным до CI.
