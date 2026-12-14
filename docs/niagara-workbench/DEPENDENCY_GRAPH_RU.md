# AVIC Module Dependency Graph — Niagara XML → Rust → HTML5

Статус: **первичная зафиксированная карта по пяти полным XML-дескрипторам**. Это рабочий реестр зависимостей, не заявление о готовности AVIC.

## Правило чтения графа

- Стрелка `A → B` означает: XML модуля A прямо объявляет зависимость от B.
- Прямые зависимости приведены дословно по атрибуту `name` в XML. Для Baja отдельно указана NRE-зависимость из `installation/dependencies/nre`.
- Транзитивные связи считаются подтверждёнными только там, где есть XML самого зависимого модуля. Если XML отсутствует в текущем корпусе, узел остаётся **неразрешённым внешним узлом**, а не выдуманной ветвью.
- Niagara dependency — это контракт совместимости/интеграции в исходной системе, но не доказательство, что AVIC обязан иметь одноимённый модуль или что функция уже реализована.
- Профили: `rt` — Station Runtime; `ux` — Niagara web UX; `wb` — Workbench. AVIC разделяет Rust backend/runtime и HTML5/JS presentation; Niagara Java/JVM код и permissions не переносятся.
- Python отсутствует во всех целевых слоях AVIC.

## 1. Проверенные XML-источники

Корпус: ветка `reference/niagara-xml-corpus`, каталог `reference/niagara-xml/modules/`. Версия Niagara 4.7.110.x (предоставленные XML).

| Niagara module | Profile | Version | Direct dependencies | XML evidence |
|---|---:|---:|---:|---|
| `baja` | rt | 4.7.110.32 | NRE `nre-core-*` (4.7.110.32) | `baja.xml` |
| `bajaui-wb` | wb | 4.7.110.32 | 7 | `bajaui-wb.xml` |
| `bacnet-rt` | rt | 4.7.110.26 | 21 | `bacnet-rt.xml` |
| `bacnet-ux` | ux | 4.7.110.32 | 30 | `bacnet-ux.xml` |
| `bacnet-wb` | wb | 4.7.110.26 | 52 | `bacnet-wb.xml` |

### 1.1 Прямые зависимости — точный список

**`baja` (rt)**

- NRE dependency: `nre-core-*`, version `4.7.110.32`, description `NRE core`.
- Внешний NRE dependency pattern не раскрывается в текущем пятифайловом Niagara module corpus. Не подменять его придуманным списком модулей.

**`bajaui-wb` (wb)**

`gx-rt`, `net-rt`, `baja`, `entityIo-rt`, `file-rt`, `gx-wb`, `fox-rt`.

**`bacnet-rt` (rt)**

`driver-rt`, `history-rt`, `schedule-rt`, `web-rt`, `net-rt`, `backup-rt`, `baja`, `platSerial-rt`, `platform-rt`, `platMstp-rt`, `platBacnet-rt`, `control-rt`, `bql-rt`, `chart-rt`, `gx-rt`, `alarm-rt`, `entityIo-rt`, `serial-rt`, `file-rt`, `query-rt`, `fox-rt`.

**`bacnet-ux` (ux)**

`driver-ux`, `bajaScript-ux`, `schedule-rt`, `web-rt`, `net-rt`, `backup-rt`, `baja`, `platSerial-rt`, `control-rt`, `chart-rt`, `jetty-rt`, `bacnet-rt`, `webEditors-ux`, `gx-rt`, `alarm-rt`, `serial-rt`, `file-rt`, `box-rt`, `fox-rt`, `driver-rt`, `history-rt`, `platform-rt`, `platMstp-rt`, `platBacnet-rt`, `bajaux-ux`, `js-ux`, `bql-rt`, `bajaux-rt`, `entityIo-rt`, `query-rt`.

**`bacnet-wb` (wb)**

`wiresheet-wb`, `bajaScript-ux`, `pxEditor-wb`, `web-rt`, `net-rt`, `template-rt`, `tagdictionary-rt`, `backup-wb`, `control-rt`, `smartTableHx-wb`, `chart-rt`, `neql-rt`, `driver-wb`, `workbench-wb`, `serial-rt`, `file-rt`, `schedule-wb`, `gx-wb`, `platform-wb`, `converters-rt`, `platBacnet-rt`, `bajaui-wb`, `history-wb`, `bql-rt`, `bajaux-rt`, `query-rt`, `search-rt`, `schedule-rt`, `backup-rt`, `baja`, `platSerial-rt`, `nsh-wb`, `wbutil-wb`, `jetty-rt`, `bacnet-rt`, `webEditors-ux`, `gx-rt`, `chart-wb`, `alarm-rt`, `template-wb`, `box-rt`, `fox-rt`, `driver-rt`, `history-rt`, `pdf-wb`, `platform-rt`, `platMstp-rt`, `queryTable-wb`, `bajaux-ux`, `js-ux`, `hx-wb`, `entityIo-rt`.

## 2. Связанный граф внутри доступного XML-корпуса

Ниже — только связи, для которых обе стороны имеют XML в текущем наборе:

```text
bajaui-wb [wb]
  ├─→ baja [rt]
  ├─→ gx-rt [XML не включён в текущий набор]
  ├─→ net-rt [XML не включён]
  ├─→ entityIo-rt [XML не включён]
  ├─→ file-rt [XML не включён]
  ├─→ gx-wb [XML не включён]
  └─→ fox-rt [XML не включён]

bacnet-rt [rt]
  ├─→ baja [rt]
  ├─→ platBacnet-rt [XML не включён]
  ├─→ platMstp-rt [XML не включён]
  ├─→ driver-rt [XML не включён]
  ├─→ history-rt / schedule-rt / alarm-rt [XML не включены]
  └─→ остальные прямые зависимости перечислены в §1.1

bacnet-ux [ux]
  ├─→ bacnet-rt [rt]  [XML есть]
  ├─→ baja [rt]       [XML есть]
  ├─→ bajaux-ux [ux]  [XML не включён]
  ├─→ bajaux-rt [rt]  [XML не включён]
  └─→ остальные прямые зависимости перечислены в §1.1

bacnet-wb [wb]
  ├─→ bacnet-rt [rt]  [XML есть]
  ├─→ bajaui-wb [wb]  [XML есть]
  ├─→ baja [rt]       [XML есть]
  ├─→ wiresheet-wb / driver-wb / workbench-wb [XML не включены]
  ├─→ history-wb / schedule-wb / chart-wb [XML не включены]
  └─→ остальные прямые зависимости перечислены в §1.1
```

**Транзитивное замыкание пока неполное.** Например, `bacnet-wb → bacnet-rt → driver-rt` подтверждает первые два ребра из XML BACnet Workbench и BACnet Runtime, но транзитивный состав `driver-rt` нельзя продолжать без его XML. Аналогично `bacnet-wb → bajaui-wb → gx-rt`: первое ребро и зависимость bajaui-wb подтверждены, дальнейшая ветвь не раскрыта.

## 3. Сопоставление Niagara → AVIC

| Niagara module / role | AVIC target | Required shared contracts | Current evidence boundary |
|---|---|---|---|
| `baja` / rt | Rust Engineering Core + Station Runtime + Security Core | Canonical object model, typed values/quality/units, object references, jobs, files/artifacts, users/roles, authn/authz | Niagara XML подтверждает типовые семейства; не доказывает наличие каждого AVIC сервиса. Проверять реализацию и тесты отдельно. |
| `bajaui-wb` / wb | Один HTML5/JS Workbench shell | Menu/command registry, toolbar, dialogs, split panes, tabs, tree/table controls, typed property editors, binding adapter, keyboard/accessibility | Это функциональная карта UI-компонентов, не готовность каждого редактора. Общая оболочка должна использоваться всеми модулями. |
| `bacnet-rt` / rt | BACnet C worker + Rust driver model, Supervisor, Station Runtime | Network/Device/Point identity, transport lease, lifecycle, polling, quality, command path, alarms/history/schedules integration | XML dependency/type declarations не доказывают AVIC parity. C worker и Rust integration должны иметь собственные тесты. |
| `bacnet-ux` / ux | HTML5 BACnet views/adapters через Rust APIs | Same-origin API, typed forms, discovery/configuration jobs, permissions, shared Navigator/Inspector | XML подтверждает UX profile и dependency edges, но не конкретные web routes/payloads. |
| `bacnet-wb` / wb | HTML5 BACnet engineering editors | Shared Workbench shell, Network/Device managers, learn/discovery tables, property editors, export/import, contextual actions | XML подтверждает названия managers/editors и зависимости; экран и поведение AVIC требуют отдельной реализации/тестов. |

### Целевой общий путь данных и управления

```text
C protocol worker
  ↕ bounded, versioned IPC / explicit lease
Rust Supervisor + Station Runtime
  ↕ canonical Point / Device / Network model
Rust Engineering API + authorization
  ↕ typed DTOs / versioned routes
HTML5 Navigator → Workspace editors → Inspector / Property Sheet

Published Runtime:
HTML5 operator page → authorized Rust binding/read API
HTML5 command control → Rust Command Engine → RBAC / authority / interlocks / audit → runtime/worker
```

Workbench UI не должен напрямую обращаться к C worker, файлам станции, сокетам или внутренним процессам. SVG/graphics binding не является обходом Command Engine.

## 4. Обязательная схема регистрации каждого следующего XML

Для каждого дескриптора добавлять одну запись со всеми полями:

1. Exact module name, vendor/version, runtimeProfile, releaseDate.
2. Direct dependencies (точные имена и версии).
3. ModuleParts и их profile links.
4. Declared types, agents/on, facets, permissions.
5. Resolved transitive dependencies — только по реально присутствующим XML; unresolved nodes перечислять отдельно.
6. Niagara responsibility/profile: runtime, UX, Workbench или documentation.
7. AVIC Rust owner module(s), exact source paths and API routes.
8. HTML5 component(s), menu/tree/editor/property sheet registration.
9. Cross-module consumers/producers and shared contracts.
10. Tests/CI evidence on exact commit SHA.
11. Gaps, blocked edges and readiness based only on verified code/tests.

Нельзя помечать ребро AVIC как реализованное только потому, что Niagara XML объявляет dependency или HTML5 показывает карточку.

## 5. Контроль изменений

Любое изменение модуля должно проходить dependency impact review:

- входящие зависимости: кто использует этот модуль;
- исходящие зависимости: что нужно модулю;
- транзитивные consumers: какие редакторы/runtime services затрагиваются;
- стабильность DTO/API и versioning;
- миграция сохранённых проектов/artifacts;
- Rust unit/integration tests;
- browser tests;
- PC и controller deployment compatibility.

Изменение общего Point, Binding, Object ID, authorization или artifact contract требует проверки всех зарегистрированных consumers. Нельзя исправлять один экран, оставляя несовместимыми Station Runtime, Published Runtime или соседние редакторы.

## 6. Следующие XML, необходимые для закрытия транзитивных ветвей

Приоритетные отсутствующие descriptors для полного графа текущих узлов:

- Foundation / UI: `gx-rt`, `gx-wb`, `net-rt`, `entityIo-rt`, `file-rt`, `fox-rt`, `driver-rt`, `bajaux-rt`, `bajaux-ux`.
- BACnet transport/runtime: `platBacnet-rt`, `platMstp-rt`, `platSerial-rt`, `serial-rt`, `platform-rt`.
- BACnet Workbench: `driver-wb`, `workbench-wb`, `wiresheet-wb`, `pxEditor-wb`, `history-wb`, `schedule-wb`, `chart-wb`, `bajaui-wb` (already present).

Это список для пополнения корпуса, а не утверждение, что перечисленные XML отсутствуют во всех пользовательских сообщениях/архивах. В текущем каталоге полных XML этого набора они не подтверждены.

## Источники и точность

- `reference/niagara-xml/modules/baja.xml` — blob SHA `1bf17dc55b8dede8fb027d949d011f696701d7f2`.
- `reference/niagara-xml/modules/bajaui-wb.xml` — blob SHA `09850efd47011079bef01e35006cbcd4df39fe90`.
- `reference/niagara-xml/modules/bacnet-rt.xml` — blob SHA `ae4123487cbfc10dc99af6fec5dcfde95dd8c8de`.
- `reference/niagara-xml/modules/bacnet-ux.xml` — blob SHA `d46bf16a99c3aa0450ca98e647cb731d55e1ff68`.
- `reference/niagara-xml/modules/bacnet-wb.xml` — blob SHA `4531d2b8b3c8bfdf37310ec162b7731cfdea2df3`.

Пять XML — проверенная начальная выборка, не полный Niagara corpus и не полный AVIC dependency graph. Реестр расширяется по мере получения остальных XML и подтверждения AVIC source/test evidence.


## 7. Реестр XML, присланных пользователем

**Исправление полноты:** предыдущая версия ошибочно свела пользовательский XML-корпус к пяти дескрипторам BACnet/Baja, найденным в Git-репозитории. Пользователь действительно присылал и другие полные module descriptors, а также отдельные web XML-фрагменты. Ниже разделяем подтверждённые файлы Library и сообщения, содержание которых восстановлено из истории. Не подменять отсутствие файла в Git отсутствием исходного сообщения.

### 7.1 Полные module descriptors, сохранённые в Library

| XML module | Profile | Version | Source file in Library | Verification |
|---|---|---|---|---|
| `bacnet-rt` | rt | 4.7.110.26 | `Вставленный текст(4).txt` | Полный XML, 496 lines; 21 direct dependency |
| `bacnet-ux` | ux | 4.7.110.32 | `Вставленный текст(5).txt` | Полный XML, 276 lines; 30 direct dependencies |
| `bacnet-wb` | wb | 4.7.110.26 | `Вставленный текст(6).txt` | Полный XML, 255 lines; 52 direct dependencies |
| `baja` | rt | 4.7.110.32 | `Вставленный текст(7).txt` | Полный XML, 471 lines; NRE dependency находится в `installation/dependencies`, не в обычном `<dependency>` списке |
| `bajaui-wb` | wb | 4.7.110.32 | `Вставленный текст(8).txt` | Полный XML, 220 lines; 7 direct dependencies |

Эти пять XML подтверждены чтением полных Library-файлов, а не только поисковыми сниппетами. Те же дескрипторы присутствуют в Git corpus; это дубликаты источника, не пять дополнительных модулей.

### 7.2 Полные XML, подтверждённые в сообщениях пользователя

| Module | Confirmed contents | What must be extracted into corpus |
|---|---|---|
| `bajaScript-ux` | Пользователь прислал полный XML Tridium 4.7.110.32; объявлены dependencies, `IBajaScriptTypeExt` и `BajaScriptTypeExt`, permissions | Сохранить исходное сообщение целиком; извлечь точные dependencies/types/permissions |
| `bajaux-rt` | Пользователь прислал полный XML; объявлены dependencies, `WbOrdTargetResolver`, permissions и `modulePart bajaux-ux` | Сохранить исходное сообщение целиком; извлечь точные dependencies/types/permissions/moduleParts |

Эти два дескриптора **не должны оставаться просто названиями в переписке**. Их нужно восстановить из соответствующих сообщений и записать как исходные XML-файлы в `reference/niagara-xml/modules/`. Пока текст не перенесён, exact dependency list здесь не реконструировать по памяти.

### 7.3 XML-фрагмент веб-приложения — не module descriptor

Пользователь также прислал фрагмент `web-app`:

- servlet name: `webwidget`;
- servlet class: `com.tridium.ux.WbWebWidgetServlet`;
- servlet mapping: `/webwidget/*`.

Это реальная точка интеграции Niagara Workbench Web View, но фрагмент нельзя записывать как полный module descriptor `web-app`. Хранить отдельно, например в `reference/niagara-xml/fragments/web-app-webwidget-servlet.xml`, с происхождением из сообщения пользователя. В этом присланном фрагменте `bajaui-wb` не объявлен.

### 7.4 Не выдавать неподтверждённые названия за присланные полные XML

Ранее в ответах перечислялись `control-rt`, `gx-rt`, `gx-ux`, `svgBatik-wb`, `program-rt`, `kitControl-ux` и другие. Пока исходный пользовательский XML не восстановлен и не проверен, эти названия не считать подтверждёнными полными descriptors. Наличие названия в dependency list BACnet также не означает, что пользователь прислал XML этого модуля.

### 7.5 Обязательное продолжение восстановления

1. Найти все Library-файлы и сообщения, содержащие XML, а не только Git-каталог.
2. Сопоставить каждый XML по `module name`, версии, profile и build metadata, чтобы устранить дубликаты.
3. Перенести полные descriptors без изменения содержимого в corpus; отдельно хранить web-app/servlet и иные XML-фрагменты.
4. Для каждого полного XML извлечь прямые dependencies, moduleParts, types, agents/on, facets и permissions.
5. Построить транзитивные связи только по доступным XML; отсутствующие модули обозначать unresolved.
6. Привязать XML к Rust owners, HTML5 consumers, API contracts и тестам. Не приписывать AVIC готовность по одному XML.

