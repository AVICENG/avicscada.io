# Niagara Workbench — verified source map and HTML5/Rust port contract

Status: source inventory verified against `niagara2.zip` (Niagara 4.7.110.32 module metadata and bytecode class names). This document defines the structural baseline before further feature implementation. It is not a claim that the port is complete.

## 1. Authoritative source

Archive: `niagara2.zip` (74,155,571 bytes; 148 top-level entries).
Verified Workbench/UI modules include:
- `workbench-wb.jar` — Workbench shell, navigation, sidebars, commands, views, tables, dialogs, console and jobs.
- `bajaui-wb.jar` — shared Baja UI controls, tree-table and table primitives.
- `html-wb.jar` and `hx-wb.jar` — HTML/Hx view and widget infrastructure.
- `icons-ux.jar` — Niagara icon resources (including `x16/`).
- `workbench-wb.jar!/META-INF/module.xml` identifies Niagara Workbench 4.7.110.32 and declares its source component types and dependencies.

The archive is treated as a behavioral and visual specification. Java classes are inspected to recover contracts; Java/JVM is not added to AVIC.

## 2. Verified Workbench shell composition

The source class inventory establishes these distinct shell responsibilities:

| Niagara source type | Port responsibility |
|---|---|
| `com.tridium.workbench.shell.BNiagaraWbShell`, `javax.baja.workbench.BWbShell` | Main Workbench shell and lifecycle |
| `com.tridium.workbench.shell.BNiagaraWbFrame`, `BNiagaraWbWebShell` | Desktop/web shell hosting and frame behavior |
| `com.tridium.workbench.shell.BSideBarPane` | Sidebar host and pane layout |
| `com.tridium.workbench.sidebars.BNavSideBar` | Navigator sidebar |
| `com.tridium.workbench.sidebars.BPaletteSideBar` | Palette sidebar — separate from Navigator |
| `com.tridium.workbench.shell.BViewTabbedPane`, `BViewTab` | Central multi-view/tab workspace |
| `com.tridium.workbench.console.BConsolePane`, `BConsole` | Console and command output |
| `com.tridium.workbench.sidebars.BJobSideBar`, `com.tridium.workbench.shell.BJobStatusBar` | Background jobs and job status |
| `com.tridium.workbench.shell.BNiagaraWbLocatorBar` | Locator/path navigation |
| `com.tridium.workbench.shell.WbCommands` | Shell command catalog and menu/toolbar actions |
| `com.tridium.workbench.nav.BWorkbenchScheme` | Workbench navigation scheme and path semantics |

### Required HTML5 shell regions

1. **Menu bar** — Niagara menu/action model; menus and commands are source-derived, not AVIC-invented sections.
2. **Toolbar / locator row** — contextual toolbar, back/forward/up-level, locator path and view actions.
3. **Navigator sidebar** — its own persistent tree, selection, expand/collapse, refresh/sync, navigation context and context menus.
4. **Palette sidebar** — a second independent sidebar with its own component hierarchy, search/filter, sorting, preview and open/drag behavior. It must not be a tab that replaces Navigator inside one shared tree.
5. **Central workspace** — independently opened views in tabs; active tab, close/close-other, next/previous and refresh semantics.
6. **Console** — dedicated output/command pane, not a dashboard card.
7. **Job/status region** — background job monitoring and shell status.
8. **Dialogs/popups** — modal lifecycle, validation, cancel/accept, keyboard and focus behavior.
9. **Optional sidebars/inspectors** — only where the Niagara source registers them; do not force a permanent AVIC right-hand inspector.

The shell must preserve resizable/splittable pane behavior and independent sidebar visibility/state. Exact dimensions, icons, spacing, fonts, colors and interaction states must be measured from Niagara resources/screenshots or source behavior rather than guessed.

## 3. Verified Navigator implementation surface

Source classes:
- `javax.baja.workbench.nav.tree.BNavTree`
- `NavTreeModel`, `DefaultNavTreeModel`, `NavTreeNode`, `NavTreeNodeRenderer`
- `NavTreeController`, `NavTreeSelection`, `NavTreeSubject`
- `com.tridium.workbench.sidebars.BNavSideBar` and its model/controller/refresh/sync/go-into commands
- `com.tridium.workbench.nav.BNavContainerView`
- `BNavFileEditor` and its expand/collapse, reorder, new/edit and show-components/show-files commands
- `BNavMenuAgent`, `BComponentMenuAgent`, `BFileMenuAgent`, `BHostMenuAgent`, `BSessionMenuAgent`

Port requirements:
- Model the tree as typed nodes with stable identities, parent-child relationships, source-backed display names, capabilities and expansion state.
- Keep Navigator selection distinct from the currently active workspace tab.
- Implement source-backed context menus and command availability; disabled/unavailable commands remain disabled rather than becoming fake actions.
- Support navigation, refresh, synchronization, go-into/up-level and component/file views where the corresponding Station/API capability exists.
- Do not hardcode a decorative list of guessed tree folders as a substitute for the canonical model.

## 4. Verified Palette implementation surface

Source classes:
- `com.tridium.workbench.sidebars.BPaletteSideBar`
- `com.tridium.workbench.util.BPalettePane`
- `BPaletteSideBar$ComponentPreview`, `Sorter`, `Item`, `Open`
- `BPalettePane$Model`, `Controller`, `Browse`, `Item`

Port requirements:
- Palette has its own tree/list model and independent selection.
- Search/filter and sorting operate on actual registered component types.
- Preview/open/drag operations use a typed component descriptor and a valid target editor.
- A component may only be inserted when its Niagara-derived type/slot contract and target editor accept it. No fake palette entries that cannot be created.

## 5. Workspace, commands and view contracts

Verified classes include:
- `BViewTabbedPane`, `BViewTab`, `BWbEditor`, `BWbView`, `BWbComponentView`
- `WbCommands` and command groups for open, close, save, save-all, print, refresh, navigation, sidebar visibility, console and tab navigation
- `BMgrTable`, `BLearnTable`, `BTemplateTable`, `BComponentTable`, `BBqlTable`
- `BMgrEditDialog`, `BFieldEditorSheet`, `BOptionsEditor`, `BSaveAllDialog`
- `BConsolePane`, `BConsole`, `BJobMonitorPane`, `BJobBar`

Port requirements:
- A view is opened by a typed navigation target and resolves to an editor/view implementation; it is not merely a route name rendered as a generic page.
- Tabs retain per-view state and dirty/save state.
- Table views preserve column definitions, sorting, selection, editing, context commands and paging where the source provides them.
- Save/close prompts protect dirty editors. Console output and background job state are separate streams.

## 6. Rust and browser boundary

The current branch already contains a canonical Rust Engineering Tree read path:
- `avic-engineering-core/src/tree_api.rs`
- `station_tree_api.rs`
- `engineering_tree_service.rs`

The tree API is read-only and projects persisted Project/Station configuration. It exposes typed node kinds, stable IDs, parent IDs, revisions, configuration state and capabilities. The service reads one committed transactional snapshot. The browser must not invent Station/Network/Device/Point state or use runtime telemetry as configuration.

Target ownership:
- **Rust**: canonical Project/Station model, source-derived Niagara type/extension catalog, tree projection, validation, command authorization, mutations, audit, persistence, view/editor descriptors, runtime and job state.
- **HTML/CSS/JavaScript**: Niagara-faithful shell, independent Navigator and Palette, view rendering, selection/drag/drop, keyboard/mouse interaction, tabs, dialogs, console presentation and layout state.
- **No Python in product, UI, tests, scripts, build or CI.**
- **No Java/JVM runtime in AVIC.** Java bytecode is analysis input only.

## 7. Implementation order and acceptance gates

1. Finish the source-derived structural inventory and node/view/command contracts.
2. Rebuild the shell geometry and independent Navigator + Palette sidebars.
3. Reproduce the central tabbed workspace, locator, toolbar, console, job/status regions and dialogs.
4. Port Navigator/Palette models and interactions to Rust contracts + browser rendering.
5. Port view/editor families one by one from verified Niagara source contracts.
6. Connect all actions to typed Rust APIs; no fake buttons, placeholder commands or hardcoded sample tree.
7. Compare screenshots and interaction traces against the Niagara reference at matching viewport sizes.
8. Run browser/UI tests and Rust tests; verify no files or commits land on BACnet or Modbus branches.

“100% copy” is an acceptance target, not a status claim. It is only complete when visual parity, structural parity, and supported interaction parity are demonstrated against the source reference.
