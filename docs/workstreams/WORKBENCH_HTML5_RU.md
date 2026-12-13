# Рабочее направление: HTML5 Workbench

## Цель
Построить новый HTML5/JavaScript Workbench AVIC с Niagara-подобной инженерной компоновкой, используя Rust-owned canonical model и API. Старый Python UI/tree не переносить.

## Область работ
- Светлый Workbench shell: верхние меню/toolbar, левое дерево, центральное рабочее место, нижний Inspector/property sheet.
- Shell contracts по `workbench-wb`: app shell/profile/plugin/editor/view, tabbed workspace, locator/path bar, status/job bars, resizable sidebars/panes, notifications, save-all and recent items. Реализовать AVIC-native HTML5 equivalents, не переносить Java/AWT/JavaFX shell.
- Navigation contracts: `NavTree`, `NavSideBar`, `NavMenuAgent` и отдельные menu agents для Component/File/Host/Session/FOX session/VirtualGateway/BogFile. Действия меню формируются по типу объекта и permissions; контекстное меню не должно быть одинаковым для всех узлов.
- Workspace/tool contracts: Workbench/Tool schemes, ToolSpace, `ViewTab`/`ViewTabbedPane`, `WbView`/`WbComponentView`, bookmark manager/tree/menu, palette/job/bookmark sidebars, tool/service manager, console, component finder and file search.
- Command Shell evidence (`nsh-wb`): Niagara manifest identifies a Workbench Command Shell module but exposes no command classes, command catalog, syntax or execution contract. AVIC console must therefore be designed from AVIC requirements, not guessed from this manifest: Rust-owned allowlisted command registry, per-command capabilities/RBAC, argument validation, audit records, safe output handling, and explicit confirmation for destructive/privileged operations. Never reproduce Niagara's broad Java file/socket permissions.
- Inspector/editor contracts: `PropertySheet` с root/complex/atomic entries, field-editor bindings, typed editors (Boolean/Integer/Float/String/Password/Time/Status/Ord/Permissions/Image/Font/Geometry/Units etc.), `SlotSheet` и `TypeSlotSheet`. AVIC editors должны быть типизированы по Rust schema и проверять права на чтение/запись.
- Connection/auth surfaces: Platform/Device/Station connection types, FOX/Host connection handlers, login panes, credential manager and authentication response handlers. Это evidence наличия поверхностей подключения/входа, не спецификация криптографии или session protocol.
- RU/EN localization.
- Resizable navigation tree и панели; сохранение layout/preferences.
- Project → Station → Network → Driver → Controller/Device → Points.
- Canonical hierarchy model is distinct from its visual tree: typed hierarchy spaces/schemes/scopes/tags and level definitions (entity, grouping, list, query, relation), level elements and sorting; runtime cache/jobs and FOX hierarchy channel/space. Workbench provides a hierarchy property area for `HierarchyScheme`, per-`LevelElem` context-menu integration, and role-hierarchy editing/management. These are verified extension points, not proof of the exact Navigator screen layout or every menu command.
- Контекстные меню и действия для каждого поддерживаемого типа узла; 3-dot menus без мёртвых пунктов.
- Tabs/workspace для FBD, graphics/mnemoschemes, trends, schedules, alarms/events/history, dashboards.
- SVG resource workflow: SVG как отдельный графический файл/ресурс; открытие и preview; импорт в graphics library; использование как элемент мнемосхемы; проверка размера/viewBox, ссылок и внешних ресурсов; безопасный отказ при неподдерживаемом/опасном содержимом.
- Login/operator pages и licensing surfaces через web-security API.
- HTML5/JS UI; C protocol workers и Rust runtime не исполняются в UI.

## Не входит
- Инженерная бизнес-логика, compiler, Scheduler, protocol I/O, storage и authorization policy в JavaScript.
- Перенос или обёртывание старого Python tree/Workbench.
- Не создавать UI для функций, у которых ещё нет реального API/контракта.
- Не переносить Batik/Java permission model в AVIC. SVG parsing/validation выполняются безопасным AVIC-native компонентом; браузерный renderer не получает произвольный доступ к файлам, сети, окружению или процессу.

## Архитектурные владельцы
Rust владеет canonical tree model, commands, validation, page/binding contracts, access decisions и artifact state. HTML/JS отвечает за представление, взаимодействие и локальное состояние UI.

## Последовательность
1. Инвентаризировать текущие HTML/JS и удалить ошибочные legacy UI paths по правилам репозитория.
2. Зафиксировать shell layout и component contracts.
3. Реализовать tree/navigation, resizable panes и inspector.
4. Подключить реальные Rust APIs для project/station/device/points.
5. Добавлять workspace views по мере готовности соответствующих подсистем.
6. Реализовать SVG resource lifecycle: inspect → validate → preview → library/import → bind/place on graphics page.
7. Проверить SVG fixtures: valid/basic shapes, text/fonts, gradients, transforms, embedded raster, malformed XML, external href/script/event handlers, oversized dimensions.
8. Проверить keyboard/mouse/context menu, localization, permissions и end-to-end flows.

## Критерии готовности
- Нет Python runtime/UI artifacts в целевой цепочке.
- Нет фиктивных пунктов меню и dead-end действий.
- Все отображаемые данные поступают из canonical Rust model/API.
- Tree/Inspector/context actions работают с permission checks; доступ к иерархическим разделам учитывает назначенные пользователю/роли иерархии.
- Проверены desktop viewport, resize, RU/EN, keyboard/mouse и Linux/Windows CI.

## Источники
- docs/NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md
- docs/NIAGARA_MODULE_EVIDENCE_REGISTER_RU.md
- Niagara evidence: `workbench-wb`, `html-wb`, `bajaui-wb`, `bajaux-rt/ux`, `js-ux`, `bajaScript-ux`, `web-rt`, `webEditors-ux`, `hx-wb`, `gx-rt/gx-wb`, `pxEditor-wb`, `svgBatik-wb`, `hierarchy-rt/ux/wb`. `nsh-wb` получен: manifest подтверждает только Niagara Command Shell module и Java permission declarations; командный API/синтаксис в нём не раскрыт.
- Не копировать Niagara proprietary implementation; использовать функциональные наблюдения и AVIC-native код.
