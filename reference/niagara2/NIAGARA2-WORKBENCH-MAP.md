# Niagara 2 Workbench — source-derived port map

This document records the concrete Workbench contracts found in the supplied `niagara2.zip`.
It is a porting map for the Rust + HTML/CSS/JavaScript implementation. The Java class names
are reference evidence only: AVIC must not ship a JVM or Java runtime.

## Source inventory inspected

| Archive member | Relevant contents | AVIC destination |
|---|---|---|
| `workbench-wb.jar` | Workbench shell, navigation tree, path bar, view tabs, console, sidebars, menus and commands | HTML shell + Rust Station/UI contracts |
| `bajaui-wb.jar` | Tree/table models, menu bar, toolbar, tabbed panes, theme abstractions | Reusable web controls and component models |
| `hx-wb.jar` | HX tree, path bar, toolbar, tabbed pane, web widget shell | HTML5 view layer |
| `themeIQVision-ux.jar` | IQVision HX/UX/FX CSS, LESS, Source Sans Pro fonts, icon override, sprite assets | CSS tokens, fonts and icon assets |
| `icons-ux.jar` | Niagara x16/x32 icon catalogue | `assets/niagara/icons/` |

## Workbench shell composition

The shell is not just a tree plus a central page. The source class inventory identifies these
separate responsibilities:

| Workbench responsibility | Source classes / evidence | Ported responsibility |
|---|---|---|
| Main shell and lifecycle | `BWbShell`, `BNiagaraWbShell`, `BNiagaraWbWebShell`, `WbMain` | Application shell, session lifecycle and layout state |
| Navigation tree | `BNavTree`, `NavTreeModel`, `DefaultNavTreeModel`, `NavTreeNode`, `NavTreeNodeRenderer`, `NavTreeController`, `NavTreeSelection` | Data-driven Navigator tree; node renderer, selection, refresh and context actions |
| Navigation sidebar | `BNavSideBar`, `NavListModel`, `NavWrapper`, `SyncTree`, `NewTree`, `GoIntoCommand` | Navigator sidebar modes, tree synchronization and navigation scope |
| Path bar | `BPathBar`, `BPathBarTextField`, `BPathBarButton`, `BPathBarAgent`, `BStationPA`, `BFilePA`, `BModulePA`, `BSlotPA`, `BTagPA` | Typed path segments, editable ORD, history and segment menus |
| View tabs | `BViewTab`, `BViewTabbedPane`, `BMiniTabbedPane` | Multiple open object views, active tab, close/reorder and tab history |
| Sidebars | `BWbSideBarManager`, `BWbSideBar`, `BPaletteSideBar`, `BBookmarkSideBar`, `BJobSideBar` | Dockable/closable sidebars with independent content models |
| Console | `BConsole`, `BConsolePane`, `BConsoleBuffer`, `BConsoleEntry`, `ConsoleWriter` | Command console, output buffer, links and command history |
| Status | `BWbStatusBar`, `BJobStatusBar` | Runtime/session status and background job state |
| Commands | `WbCommands`, `BSessionMenuAgent`, `BHostMenuAgent`, `BComponentMenuAgent`, `BFileMenuAgent` | Context-sensitive commands resolved from selected object/session type |
| Toolbar/menu | `BMenuBar`, `BToolBar`, `BFxMenuBar`, `BFxToolBar` | Menu model, toolbar groups, enabled state and command dispatch |

## Required visual regions

The HTML shell must preserve independent regions and their resizing/visibility state:

1. Window/title and application profile.
2. Main menu bar with source-derived popup menus.
3. Toolbar with icon groups, separators, overflow and quick search.
4. Navigator sidebar with selectable navigation modes and a real hierarchical tree.
5. Resizable splitter between Navigator and work area.
6. Path bar with typed segments and dropdown navigation.
7. Multi-view tab strip and central view host.
8. Optional sidebars (Navigator, Palette, Bookmarks, Jobs), not invented fixed cards.
9. Resizable Console region.
10. Status/job strip.

The current static preview is only a shell scaffold. It must not be presented as a completed Niagara copy
until the actual component behavior, dimensions, typography, icons and screenshots are compared.

## Theme source

The IQVision theme archive contains:
- `fx/theme.css`, `hx/theme.css`, `ux/theme.css`;
- `less/palette.less`, `less/fonts.less`, `less/contextMenu.less`, `less/hx.less`, `less/ux.less`;
- Source Sans Pro Light, Regular and Semibold WOFF/TTF font files;
- `imageOverrides/icons/x16/workbench.png` and x32 equivalent;
- `sprite/sprite.css` and `sprite/sprite.png`.

The IQVision palette values extracted from the source LESS are:

| Token | Value |
|---|---|
| Background | `#ffffff` |
| Foreground | `#4d4d4d` |
| Primary | `#105ccd` |
| Secondary dark | `#3d3d3d` |
| Secondary slate | `#696f79` |
| Neutral 1–5 | `#f9f9f9`, `#ebebeb`, `#c1c1c1`, `#a9a9a9`, `#808080` |
| HX window | `#f3f3f3` background, `#000000` foreground |
| Context menu | `#333333` background, `#ffffff` foreground |
| Selection | `#306bc2` |
| Trend accent | `#ff7800` |

## Implementation order

### A. Structure before behavior
- Build the shell regions and responsive/resizable layout.
- Model Navigator nodes, typed paths, view tabs and sidebar slots as separate data structures.
- Keep the tree empty/disconnected when there is no Station session; do not synthesize fake device/point data.
- Keep object-specific commands attached to the selected object type and session state.

### B. Component behavior
- Implement navigation tree expand/collapse, selection, refresh and context menus.
- Implement typed path-bar navigation and its segment menus.
- Implement multi-tab open/close/activate/history.
- Implement sidebar open/close/mode selection.
- Implement console buffer, command history and job/status notifications.
- Implement menu/toolbar command enablement from permissions and current selection.

### C. Source parity
- Port the exact IQVision CSS selectors/tokens and real fonts/icons.
- Compare screenshots at fixed viewport sizes and capture menu, toolbar, Navigator, path bar,
  tabs, context menu, Console and status states.
- Do not claim pixel parity until those comparisons pass.

## Non-goals / constraints
- Do not copy Java bytecode into AVIC or introduce a JVM.
- Do not add Python to the product, tests, scripts, build or CI.
- Do not mix BACnet or Modbus implementation work into this UI branch.
- Do not invent a fake Station tree or placeholder device inventory.
