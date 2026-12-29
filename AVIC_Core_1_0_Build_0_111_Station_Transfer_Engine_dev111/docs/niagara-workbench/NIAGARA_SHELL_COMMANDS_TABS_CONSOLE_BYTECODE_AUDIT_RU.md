# Niagara Workbench: shell, commands, tabs and console — bytecode audit

Источник: `niagara2.zip`, `workbench-wb.jar`, `bajaui-wb.jar`, Niagara 4.7.110.32. Проверены объявления классов и методов через `javap -p`; это не перенос Java-кода дословно, а подтверждённая карта поведения.

## Shell

`com.tridium.workbench.shell.BNiagaraWbShell` наследует `javax.baja.workbench.BWbShell`, реализует Niagara shell peer factory и navigation listener. Shell владеет:
- `BWbProfile profile`;
- `WbCommands commands`;
- `BWbPane pane`;
- file/directory choosers и BQL query builder;
- набором activity listeners.

Подтверждённые операции: lifecycle `started/stopped/initShell/shutdownShell`; active ORD/ORD target/view/view ID; update command states; hyperlink navigation; dirty plugin state; navigation events; confirm close/hyperlink; tree sync; resolve ORD; activity/timeout handling; save view; open/get Console; tab access.

`BSideBarPane` — отдельный edge-pane host. Он получает `IWbSideBarManager`, открывает/закрывает sidebar instances, закрывает все панели, переключает layout mode, сохраняет/восстанавливает layout через pickle и рисует собственную оболочку.

`BWbSideBarManager` хранит массив реальных `BIWbSideBar` instances и предоставляет `openSideBar`, `closeSideBar`, `closeAllSideBars`, `hasOpenSideBars`, `serialize`, `deserialize`, `openMode`, `listSideBars`. Значит состояние sidebar — не просто CSS visibility; оно имеет manager-owned lifecycle и сериализацию.

## Commands

`com.tridium.workbench.shell.WbCommands` — центральный реестр команд и построитель меню/toolbar. В объявленном API присутствуют:
- окна/вкладки: `newWindow`, `newTab`, `closeTab`, `closeOtherTabs`, `nextTab`, `prevTab`;
- открытие: `open`, `openOrd`, `openFile`, `openDir`, `openQuery`, `findStations`;
- сохранение: `save`, `saveAll`, `saveBog`, `bogProtection`;
- навигация: `back`, `forward`, `upLevel`, `recentOrds`, `refresh`, `refreshTabs`, `home`;
- редактирование: `cut`, `copy`, `paste`, `pasteSpecial`, `duplicate`, `delete`, `rename`, undo/redo;
- поиск/редактор: find/findNext/findPrev/replace/goTo/gotoFile/findFiles/replaceInFiles;
- console: consolePrev/consoleNext/consoleKill, ConsoleGroup, hideConsole, console;
- sidebar/mode: sideBarMenu, showSideBar, sideBars, modeSelectionGroup и режимы none/mini/single/double/master;
- help/about и tools/options.

Класс строит File/Edit/Search/Bookmark/Tools/Sidebar/Window/Help menus и toolbar, обновляет доступность команд относительно активной вкладки и активного view. В HTML нельзя показывать действие включённым без проверки capabilities и наличия серверной операции.

## Tabs / workspace

`BViewTabbedPane` наследует `BTabbedPane`; управляет экземплярами `BViewTab`, drag/swap поведениям и активной вкладкой.

`BViewTab` хранит собственные:
- ORD и resolved target;
- view agent / agent list / активный `BWbView`;
- path-bar agents;
- undo manager;
- историю и состояние ошибки/fault.

Подтверждённые методы: get/update ORD, target, agents, view, display name; append/back/forward history; updateShell; activate/deactivate; closeTab; stopView; proxy-session notification. Следовательно, вкладка — stateful editor session, а не только заголовок вкладки. При закрытии нужны lifecycle/dirty-state checks; переключение вкладок меняет shell command states и locator.

## Console

`BConsole` — самостоятельный pane с prompt, command entry, scrollbar, buffer, NShell, history и execution callback. API содержит appendBreak/appendLine, show/showLast, next/prev, command history, exec (с callback), kill/inExec, updatePrompt, cls, dump, showStatus и scroll handling. `BConsolePane` — отдельный edge-pane renderer для console buffer/entry.

HTML console поэтому должна различать поток вывода, prompt/input, историю команд, выполняющуюся задачу, остановку команды и прокрутку; кнопка Clear не эквивалентна полному console lifecycle.

## Locator

`BNiagaraWbLocatorBar` наследует `BWbLocatorBar` и связывает shell с `BPathBar` и `BNiagaraWbBrowserBar`. Обновление locator зависит от текущего `BViewTab`; это не просто текстовое поле ORD без связи с активной вкладкой.

## Порт в AVIC

- Rust: реестр разрешённых команд, проверка capability/RBAC, ORD/navigation resolution, lifecycle editor sessions, dirty state, background jobs, console execution policy, sidebar profile state.
- HTML/JS: shell/menu/toolbar/locator, tab state presentation, independent sidebars, console buffer/history UI, keyboard and pointer behavior.
- Неисполняемые placeholders не должны маскироваться под Niagara commands. Каждая команда включается только после подключения к соответствующему typed Rust endpoint.
- Ветка не получает Java/JVM. Восстановление контракта идёт по байткоду и module metadata.
