# Реестр полученных материалов Niagara → AVIC

**Версия реестра:** 1.0  
**Дата фиксации:** 2026-12-13  
**Источник:** XML-манифесты Niagara 4.7.110.32, присланные пользователем в диалоге, и отдельный фрагмент web-app servlet XML.  
**Связанный проектный документ:** [NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md](./NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md)  
**Правило:** этот реестр фиксирует, какие материалы были получены и какие сведения из них уже разобраны. Он не подменяет оригинальные XML-файлы и не доказывает точную реализацию Niagara там, где доступен только manifest.

## 1. Инвентаризация материалов

Статусы:
- **Разобран** — содержимое manifest было проанализировано и отражено в накопленной архитектурной карте.
- **Разобран, повтор** — пользователь присылал тот же manifest повторно; повтор не считается новым модулем.
- **Фрагмент разобран** — получен отдельный XML-фрагмент, а не полный module manifest.
- **Не предоставлен / отсутствует** — не получен; не запрашивать повторно, если явно помечен как недоступный.

### Основа Workbench, UI и JavaScript

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `html-wb` | Разобран; был повтор | Workbench UI framework |
| `nsh-wb` | Разобран | Niagara Command Shell Workbench module. Manifest подтверждает имя/назначение модуля, профиль `wb`, зависимость только от `baja` и Java permission declarations для Workbench/Station/all. В manifest отсутствуют `<types>` и классы команд, поэтому конкретные команды, синтаксис, интерактивный shell UI и command execution contract не установлены. Разрешения старой Java-среды (включая широкий доступ к файлам/сети) не переносить в AVIC; AVIC command console должна использовать Rust-owned command registry, RBAC/capability checks, allowlisted operations, audit trail и подтверждение опасных действий. |
| `workbench-wb` | Разобран | Главный Workbench module. Подтверждены shell/plugin/profile/editor/view contracts; locator/status bars; tabbed workspace; NavTree/NavSideBar и type-specific menu agents; bookmarks; PropertySheet/field editors/slot sheets; Palette/Job/Bookmark sidebars; tools/service manager/console; login/credentials/connection handlers; file/PX views, search, component finder, job monitor, kiosk profiles и web browser widgets. Зависит от `nsh-wb`, `bajaui-wb`, `bajaux-rt/ux`, `web-rt`, `fox-rt`, `platform-rt`, `history-rt`, `alarm-rt`, `gx-rt/wb` и других модулей. Manifest подтверждает архитектурные точки расширения Workbench, но не раскрывает точный экранный layout, все меню или поведение каждого editor. |
| `nsh-wb` | Указан как зависимость `workbench-wb` и `hierarchy-wb`; собственный manifest ещё не получен | Не считать его содержимое известным по одной зависимости. Запрашивать только если модуль реально присутствует в inventory пользователя. |
| `bajaui-wb` | Разобран | UI-компоненты, меню, toolbar, tree, panes, dialogs, widgets, tables, events |
| `bajaux-rt` | Разобран | Open Web UI Architecture, Workbench ORD target resolver |
| `bajaux-ux` | Разобран | UX интеграционные зависимости |
| `bajaux` web-app servlet XML | Фрагмент разобран | `/webwidget/*`, Workbench Web View Servlet |
| `js-ux` | Разобран | JavaScript Utilities module |
| `bajaScript-ux` | Разобран | BajaScript type-extension API surface |
| `web-rt` | Разобран | WebServer/WebService, login/auth handlers, profiles, RPC/file views |
| `webEditors-ux` | Разобран | PropertySheet, field editors, User/Role/permission editors |
| `hx-wb` | Разобран | Hx/PX views, bindings, widgets, layouts, navigation, responsive profiles |
| `themeIQVision-ux` | Разобран | IQVision theme module; manifest не содержит полную визуальную спецификацию |

### Hierarchy / navigation / role-based hierarchy

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `hierarchy-rt` | Разобран | Runtime-модель иерархий по tag queries. Подтверждены `HierarchyService`, `Hierarchy`, `HierarchyScheme`, `HierarchyScope`, `HierarchySpace`, `HierarchyTags`, `LevelDef`, `LevelElem`, сортировка уровней, определения группировок/списков/запросов/отношений, `RoleHierarchies`; присутствуют cache status/caching job и FOX hierarchy channel/space. Зависимости включают history/web/net/control/BQL/NEQL/chart/GX/alarm/entityIo/query/FOX. Manifest подтверждает типы и зависимости, но не раскрывает точный язык tag query, алгоритм формирования уровней, cache invalidation или wire/API semantics. |
| `hierarchy-wb` | Разобран | Workbench UI implementation of Hierarchies. Подтверждены `HierarchyPA` для `HierarchyScheme`, `LevelElemMenuAgent` для контекстных меню элементов, `RoleHierarchiesFE` и `RoleHierarchiesMgrAgent` для редактирования/управления ролевыми иерархиями. Зависит от `workbench-wb`, `bajaui-wb`, `nsh-wb`, `hierarchy-rt`, `fox-rt`, `pdf-wb`, `bajaux-rt/ux` и других модулей. Manifest подтверждает Workbench integration points, но не раскрывает полный экран Navigator, точный layout, команды меню или сценарии редактирования схемы. |
| Материал | Статус | Зафиксированная область |
|---|---|---|
| `hierarchy-ux` | Разобран | BajaUX implementation of Hierarchies. Подтверждены UX-типы `HierarchySpaceTypeExt` для `hierarchy:HierarchySpace`, JavaScript menu agent и chart factory для `hierarchy:LevelElem`, JS build component, compact/full editors и type extension для `hierarchy:RoleHierarchies`. Зависит от `hierarchy-rt`, `web-rt`, `webEditors-ux`, `alarm-rt`, `history-rt`, `schedule-rt`, `fox-rt`, `entityIo-rt` и других модулей. Подтверждает UX-интеграцию и связь иерархии с ролями/графиками/операторскими подсистемами; не раскрывает полную структуру дерева, алгоритм навигации или конкретный Workbench Navigator UI. |

**Важное различие:** `hierarchy-rt` указан как зависимость в manifest `hierarchy-ux`, но его собственный XML manifest пока не получен. Наличие зависимости не считается получением runtime-модуля.

### Graphics, PX, mnemoschemes и templates

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `gx-rt` | Разобран | Graphics primitives, geometry, color, font, image, transform |
| `gx-ux` | Разобран | Graphics UX/JS build integration |
| `gx-wb` | Разобран | ImageDecoder |
| `svgBatik-wb` | Разобран | SVG decoder `SvgDecoder` для `file:SvgFile`; зависит от `gx-rt`, `baja`, `file-rt`, `gx-wb`. Подтверждает Workbench SVG file decoding, но не задаёт полный SVG editor, sanitizer или browser renderer. |
| `pxEditor-wb` | Разобран | Px editor, drawing tools, layers, bindings, widget creation, property sheets |
| `template-rt` | Разобран | Template runtime model, values, bindings, file/service types |
| `template-wb` | Разобран | Template manager, config/relation/IO editors, PX templates, deployment jobs |

### FBD / Control / component libraries

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `wiresheet-wb` | Разобран | WireSheet canvas/pane/pin pad/thumbnail/PDF; повторно присланный экземпляр не считать новым |
| `control-rt` | Разобран | Base control points, writable points, totalizers, triggers, overrides |
| `control-ux` | Разобран | Trigger mode type extensions and editors |
| `control-wb` | Разобран | Override and TriggerMode field editors |
| `kitControl-rt` | Разобран | Logic, math, timers, conversions, HVAC, energy, alarm algorithm component classes |
| `kitControl-ux` | Разобран | UX type extensions/editors for KitControl components |
| `kitControl-wb` | Разобран | Specialized field editors |
| `kitIo-rt` | Разобран; был повтор | TabularConversion runtime type and proxy conversion definition |
| `kitIo-ux` | Разобран | TabularConversion UX editor/type extension |
| `kitIo-wb` | Разобран | Tabular conversion field editor/dialog |

### Driver, station network, remote and virtual objects

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `driver-rt` | Разобран | Driver framework, networks/devices/points, proxy/conversions, tuning, polling, import/export |
| `driver-ux` | Разобран | Conversion editors and type extensions |
| `driver-wb` | Разобран | Driver/device/point/archive/import/export managers |
| `niagaraDriver-rt` | Разобран | Niagara station/network, station worker/discovery, remote point proxies, sync |
| `niagaraDriver-wb` | Разобран | Station/user/point/file/history/schedule managers, virtual PX views |
| `niagaraVirtual-rt` | Разобран | Virtual gateway/station/components, typed point wrappers, cache, snapshot |
| `niagaraVirtual-wb` | Разобран | Virtual cache and NVA Workbench views |
| `fox-rt` | Разобран | FOX sessions/connections/channels, data/query/file/user/spy and authentication handlers |

### System index and database

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `systemIndex-rt` | Разобран | Generic system indexing/query/service/jobs |
| `niagaraSystemIndex-rt` | Разобран | Niagara network indexing and import/export |
| `systemDb-rt` | Разобран | System DB service/scheme and unresolved virtual handler |

### History, alarms, schedules, charts and dashboards

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `history-rt` | Разобран | Typed history records, collection, storage, recovery, queries, rollups, audit/log |
| `history-ux` | Разобран | History UX editors and DB maintenance/grouping agents |
| `history-wb` | Разобран | History editor, navigation, table/chart, live chart, export and rollup |
| `alarm-rt` | Разобран | Alarm database/state/records/classes/recipients/resolvers |
| `alarm-ux` | Разобран | Alarm UX editors, console and DB agents |
| `alarm-wb` | Разобран | Workbench/Hx/Portal consoles, details/reports/notes, managers and PDF |
| `alarm-se` | Разобран | Optional printer recipients and editors |
| `schedule-rt` | Разобран | Typed schedule models, validators, snapshot handler |
| `schedule-ux` | Разобран | Web weekly/calendar/trigger scheduler views and editors |
| `schedule-wb` | Разобран | Workbench weekly/calendar/trigger schedule editors and Hx views |
| `chart-rt` | Разобран | Base chart axis/bound/column identifier types |
| `chart-wb` | Разобран | Chart types, axes, bindings, legend, pan, PDF and Hx/PX chart panes |
| `dashboard-rt` | Разобран | DashboardService and storage permissions |
| `dashboard-ux` | Разобран | UX integration dependency profile |
| `dashboard-wb` | Разобран | DashboardPane, PDF and Hx/PX representations |

### Serialization and remaining foundation

| Материал | Статус | Зафиксированная область |
|---|---|---|
| `entityIo-rt` | Разобран | Entity Serialization module; manifest exposes description/dependency only |

## 2. Повторные отправки и правила дедупликации

Повторные отправки, которые были явно замечены:
- `wiresheet-wb` — повтор;
- `kitIo-rt` — повтор;
- `control-rt/control-ux/control-wb` — анализировались в одной серии; не считать их одним файлом, это три разных модуля;
- `html-wb` — повтор;
- `gx-rt` — ранее отдельно зафиксирован.

Дедупликация выполняется по точному module name + vendor/version + manifest identity, а не только по имени. Повторная отправка может содержать другую сборку; в таком случае она должна быть отдельной версией источника.

## 3. Известные отсутствующие материалы — не запрашивать повторно

| Материал | Статус / правило |
|---|---|
| `hx-rt` | Пользователь сообщил, что модуля нет в его наборе. Не запрашивать. Архитектуру AVIC продолжать на основании `hx-wb`, `web-rt`, `pxEditor-wb` и остальных имеющихся сведений. |
| `chart-ux` | Пользователь сообщил, что UX-модуля нет. Не запрашивать. Использовать уже изученные `chart-rt` + `chart-wb`. |
| Модули Users/Security с неподтверждёнными именами | Имена `user-rt`/`user-wb` не подтверждены в пользовательском наборе. Не утверждать, что такие XML существуют, и не просить их под вымышленным точным именем. Уже полученные сведения `web-rt` и `webEditors-ux` включены. Сначала требуется фактический inventory имён, если понадобится расширение источников. |

## 4. Что уже перенесено в архитектуру AVIC

Архитектурный документ описывает следующие соответствия:
- Niagara Workbench/UI → AVIC HTML5 Workbench;
- WireSheet + Control/KitControl → Rust FBD Type Registry, Compiler, IR и Station Runtime;
- GX/PX/HX → Rust Graphics Model + HTML5/SVG renderer/editor + binding engine;
- Driver framework + Niagara station/virtual/FOX → Rust-owned driver/point/remote contracts + C protocol workers;
- History → отдельный Rust Historian;
- Alarm → Rust Alarm/Event services and operator consoles;
- Schedule → Rust schedule model/evaluator + HTML editors;
- Chart/Dashboard → canonical chart/dashboard models + HTML renderer;
- Templates → versioned template model and deployment;
- Web/Editors/User/Role surfaces → Rust security/API + HTML property editors and managers;
- System Index/DB → separate system index and database services.

Это проектная спецификация, а не утверждение, что все эти подсистемы уже реализованы в коде.

## 5. Честная граница сохранности источников

На момент создания этого реестра:
1. Перечень модулей и извлечённые архитектурные сведения зафиксированы в Git как документация.
2. Полный оригинальный текст каждого присланного XML-манифеста **не подтверждён как отдельный архивный файл в репозитории**. Часть исходных текстов была прислана сообщениями чата, а не файлами репозитория.
3. Поэтому нельзя обещать побайтное восстановление каждого XML только по этому реестру. Реестр сохраняет инвентаризацию и смысловые выводы, но не заменяет архив первоисточников.
4. Следующий шаг для полной доказательной базы — сохранять каждый полный manifest отдельным файлом в `docs/niagara-source/4.7.110.32/<module-name>.xml`, а для каждого файла фиксировать SHA-256, vendor/version/build metadata и дату получения. Не реконструировать отсутствующий XML по памяти.
5. Любые новые XML сначала заносятся в этот реестр, затем разбираются и связываются с AVIC requirements/matrix. Ничего не считать учтённым только потому, что оно обсуждалось в чате.

## 6. Неизменные правила дальнейшей работы

- Не просить повторно уже полученные модули из таблиц выше.
- Не выдумывать названия отсутствующих модулей.
- Не приписывать manifest сведения, которых в нём нет.
- Не повышать readiness AVIC за изучение документации.
- Каждой функции назначать AVIC owner, зависимости, code paths, tests and exact CI evidence.
- Одна master compliance matrix Niagara 5 ↔ AVIC; не создавать параллельные несогласованные списки.
- Целевая продуктовая линия: C protocol workers → Rust Core/Station Runtime → HTML5/JavaScript Workbench. Python в продукт не возвращать.
