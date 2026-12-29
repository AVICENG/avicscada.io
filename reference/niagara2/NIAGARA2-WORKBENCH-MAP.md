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


## Verified Navigator API contract from `workbench-wb.jar`

The following signatures were inspected from the compiled classes in the supplied archive.
They define the source behavior to port; they are not inferred from the current HTML preview.

### `javax.baja.workbench.nav.tree.BNavTree`
- Extends `javax.baja.ui.tree.BTree` and implements `javax.baja.nav.NavListener`.
- Constructors accept a `NavTreeModel`, a `BINavNode`, or no argument.
- Selection API: `getSelectedObject()`, `getSelectedObjects()`, `getSelectionParent()`.
- Read-only state: `setReadonly(boolean)` / `getReadonly()`.
- Navigation: `expandToOrd(BObject, BOrd)`, `expandToNavNode(BINavNode)`, `setExpanded(TreeNode, boolean)`.
- Lifecycle and live updates: `started()`, `stopped()`, `navEvent(NavEvent)`.
- Transfer/commands: transfer data insert/remove, duplicate, delete, rename, drag-over/exit/drop.

### `NavTreeModel` and `DefaultNavTreeModel`
- `NavTreeModel` extends the generic `TreeModel` and maintains an ORD-to-node lookup map.
- Public model operations include `lookup(BOrd)`, `add(NavTreeNode)`, `remove(NavTreeNode)`, and `navEvent(NavEvent)`.
- Navigation event handlers are distinct: added, removed, renamed, reordered and replaced.
- `DefaultNavTreeModel` is rooted at a supplied `BINavNode`; it exposes `getRootNavNode()`, root visibility, root count and indexed root access.
- Therefore the web tree must be backed by a live navigation model and navigation events; a hard-coded list of sample rows is not equivalent.

### `NavTreeNode` and renderer/controller
- A node retains its source `BINavNode`, navigation name and ORD, icon, child array and lazy-build/refresh state.
- Node contract includes text/icon, child presence/count/index, child lookup by name or nav node, add/remove/replace child, `expanded()`, `refresh()` and `resetSession()`.
- `NavTreeNodeRenderer` provides foreground, icon, background and selection colors independently.
- `NavTreeController` owns selection actions, mouse/key handling, popup creation, double-click behavior, viewport pulse and focus.
- The HTML port must keep model, renderer and controller responsibilities separate rather than embedding all behavior in a static DOM list.

### Other shell components verified in the same archive
- `BPathBar` is a Workbench `BEdgePane`; it tracks a navigation root, path-segment buttons, editable path field, active view tab, view widget, NavFile restriction and view-menu state. It updates from a `BViewTab`.
- `BViewTabbedPane` extends `BTabbedPane`; it exposes the active tab, all tabs, modified tabs, add/remove tab and next/previous selection, and handles drag/reorder mouse events.
- `BConsolePane` is an `BEdgePane` backed by `BConsoleBuffer`, a label and a console entry. It is not merely a decorative log box.

### Port acceptance requirements derived from these signatures
1. No fabricated root/child nodes: root comes from the active navigation session.
2. Node children are loaded/refreshed through the navigation model; add/remove/rename/reorder/replace events update the tree.
3. Selection returns the selected source object(s) and parent; read-only state gates mutation actions.
4. Expand-to-ORD and expand-to-navigation-node are first-class navigation operations.
5. Rename/delete/duplicate/drag-drop are controller/model commands with source permissions and transfer semantics.
6. Path bar tracks the selected/open view tab and supports editable typed paths.
7. View tabs support multiple tabs, modified-state indication, add/remove and reordering.
8. Console has a buffer/entry contract and must not be represented as static placeholder text.


## Verified Workbench menu construction

The menu order below was read from the bytecode of
`workbench-wb.jar / com.tridium.workbench.shell.WbCommands`, not inferred from a generic IDE.

- The menu bar is assembled in this exact order: File, Edit, Search, Bookmarks, Tools, Window, Help.
- File begins with an Open submenu. Its source commands are Open Ord, Open File, Open Directory; Open Query and Find Stations are capability-gated. The rest of the File menu is assembled in the source order: New Window, New Tab, Close Tab, Close Other Tabs, Next Tab, Previous Tab; Save, Save All, Save BOG, BOG Protection; Export; Back, Forward, Up One Level; Recent ORDs, Home, Refresh, Refresh Tabs, Session Info; environment-dependent restart entries; Log Off, Close, Exit.
- Edit: Cut, Copy, Paste, Paste Special, Duplicate, Delete, Rename; Undo, Redo.
- Search: Find, Find Previous, Find Next, Replace, Go To; Go To File, Find Files, Replace in Files; Previous Console Entry, Next Console Entry.
- Bookmarks is delegated to `BBookmarkMenu`; it is not a fixed hand-authored list.
- Tools is assembled from Options plus installed tools allowed by the active Workbench profile.
- Window conditionally adds the Sidebars submenu, then Path Bar Uses Nav File, Active Plugin, Hide Console, Console, Kill Console.
- Help: Help Contents; Help on View, Guide on Target, BajaDoc on Target; Find BajaDoc; About.

The web menu currently reproduces the verified static command ordering and the Open submenu. Dynamic items remain gated until AVIC has equivalent profile, installed-tool, bookmark, sidebar, and session capability providers. A visible menu entry is not proof that its command is implemented.


## Verified toolbar construction

`WbCommands.makeToolBar()` in `workbench-wb.jar` builds the toolbar in this order:

1. Back, Forward, Up One Level (Back/Forward/Up Level have history menu controllers).
2. Separator.
3. Sidebars menu button when the active Workbench profile supports sidebars.
4. Recent ORDs, Home, Refresh, Refresh Tabs, Session Info.
5. Separator.
6. Open menu button, Save, Save BOG, BOG Protection, Export.
7. Separator.
8. Cut, Copy, Paste, Duplicate, Delete.
9. Separator.
10. Undo, Redo.

The HTML toolbar now follows this source order. The toolbar's Back, Forward, Up One Level, Sidebars, Recent ORDs, Home, Refresh, Refresh Tabs, Session Info, Open, Save, Save BOG, BOG Protection, Export, Cut, Copy, Paste, Duplicate, Delete, Undo and Redo icons now use the corresponding 16×16 PNG assets extracted from `icons-ux.jar`. This is the toolbar subset only; the full Navigator/view icon catalogue remains to be imported.
