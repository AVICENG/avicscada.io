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


## Archive expansion audit — 2026-12-29

The original `niagara2.zip` was reopened and the nested module archives were inspected directly. This section records the source files and their SHA-256 fingerprints so later UI work can be checked against the exact archive contents.

### IQVision theme module: `themeIQVision-ux.jar`

| Archive member | Bytes | SHA-256 |
|---|---:|---|
| `fx/theme.css` | 8,732 | `1718c5d04e9d1d524f8a31cb408c4460d3485857a9361303029fcef1358d6444` |
| `hx/theme.css` | 8,556 | `e965bdd90b1f9841ef8278049a3993f6959797adbaf64c9018fdc31b2444b617` |
| `ux/theme.css` | 21,601 | `109e0b7425357bfd0736a6b44578bef70875ad9585ff212ff8e349b3acaf7270` |
| `less/contextMenu.less` | 1,088 | `00ee889024312ca8f16c37bb4f58cc332c269a409c424584fcc0fd3e4ace4241` |
| `less/fonts.less` | 567 | `f14441e14734b7c89747cc87b2921dd177c78fc346d52beb17daa0acdcc64763` |
| `less/hx.less` | 3,447 | `99eb376a0e5ddca9cf8147c7caa2ec866e219870da0a0d2e1504ae224ed8422e` |
| `less/mixins.less` | 1,730 | `78730fd28087b18f6f1f0de200859352f1fe6040f55fa3df68b14f689e8a0b88` |
| `less/palette.less` | 461 | `c0fc52321151cb53aeec735d6e0d0b51bc74ba84f7da906b12dfda93ec3c3ba7` |
| `less/ux.less` | 10,875 | `a412fdab342e32430ac9f2dbc05c69317a8c531ef50bc73fd861a8f00cd76fe8` |

The same module contains the original Source Sans Pro assets:
- `fonts/SourceSansPro-Light.otf.woff` (129,732 bytes) and `fonts/SourceSansPro-Light.ttf` (293,304 bytes)
- `fonts/SourceSansPro-Regular.otf.woff` (133,352 bytes) and `fonts/SourceSansPro-Regular.ttf` (293,960 bytes)
- `fonts/SourceSansPro-Semibold.otf.woff` (134,540 bytes) and `fonts/SourceSansPro-Semibold.ttf` (292,456 bytes)

The HX LESS source defines the actual web shell geometry: `.hx-outer-content` starts at 64px from the top, fills the remaining viewport, has a 5px inset and rounded corners; `.hx-inner-content` is inset by 5px and white. The path bar uses the gray #ebebeb border surface, white path chip, inset shadow and 4px lower padding. Context menus use #333, 6px radius, 0 5px 10px black shadow, and SourceSansPro 13px. These are source rules, not inferred theme values.

### Workbench module: `workbench-wb.jar`

Bytecode inspection of `com.tridium.workbench.shell.WbCommands` confirmed the menu bar construction order and the actual menu command IDs. `makeMenuBar()` adds File, Edit, Search, Bookmarks, Tools, Window, Help in that order. The File menu's source sequence is Open submenu; New Window; New Tab; Close Tab; Close Other Tabs; Next Tab; Previous Tab; Save; Save All; Save BOG; BOG Protection; Export; Back; Forward; Up Level; Recent ORDs; Home; Refresh; Refresh Tabs; Session Info; conditional restart items; Log Off; Close; Exit. The remaining menu IDs are listed in the matching `build*Menu()` bytecode.

Verified source classes include:
- Navigator: `BNavTree`, `NavTreeModel`, `DefaultNavTreeModel`, `NavTreeNode`, `NavTreeNodeRenderer`, `NavTreeController`, `NavTreeSelection`, `NavTreeSubject`.
- Path bar: `BPathBar`, `BPathBarTextField`, `BPathBarButton`, `BPathBarAgent` and the path-adapter classes.
- Workbench shell: `BNiagaraWbShell`, `BWbShell`, `WbCommands`, `BViewTabbedPane`, `BConsolePane`, `BWbSideBarManager`.

### Icon module: `icons-ux.jar`

The archive contains 822 entries, including 794 raster image resources. This is the source inventory for the Workbench icon migration; the existing small subset in `assets/niagara/icons/x16` is not yet the complete icon set. Do not substitute generic Unicode symbols for missing source icons in the final UI.

### Current implementation boundary

The browser menu order and command IDs in `scripts/niagara-workbench.js` now follow the `WbCommands` menu construction sequence. This only ports the verified menu structure; it does not claim that the underlying Station commands, permissions, conditional visibility, localized labels, or JavaFX event behavior have been ported. Those require their corresponding source contracts and Rust/HTML implementations.


### Confirmed Java class API signatures

The following public API signatures were read from the archive bytecode with `javap` (these signatures are reference evidence only; AVIC does not ship Java):

- `BNavTree`: constructors accept `NavTreeModel`, `BINavNode`, or no args; exposes selected object(s), selection parent, read-only state, `expandToOrd`, `expandToNavNode`, `setExpanded`, lifecycle `started/stopped`, `navEvent`, and transfer operations for insert/remove/duplicate/delete/rename/drag/drop.
- `NavTreeModel`: maintains an ORD lookup map; exposes `lookup`, `add`, `remove`, and event handlers for added/removed/renamed/reordered/replaced; creates nodes from `BINavNode`.
- `DefaultNavTreeModel`: constructed with a `BINavNode`; has configurable root visibility and root count/root accessors.
- `BViewTabbedPane`: exposes `tab`, `getTabs`, `getModifiedTabs`, tab selection modification, `selectNextTab`, `selectPrevTab`, `addTab`, and `removeTab`; also handles mouse drag/reorder and tab painting.
- `BConsolePane`: is a `BEdgePane`, constructed from console buffer/label/entry and owns its paint/style selector.
- `BPathBar`: is a `BEdgePane`; owns a root, path buttons, text field, current tab/view, navigation-file restriction and view-menu flags; exposes `setRestrictToNavFile`, `setShowViewMenu`, layout/paint, and `update(BViewTab)`.

These signatures correct the browser-side component boundaries: the Navigator is not a generic file-tree widget; the path bar is tied to the active Workbench view tab; the tab strip has modified-tab tracking and drag/reorder; the console is an edge pane rather than a free-standing log card.


### Source LESS files copied into the branch

The original source files below are now present verbatim under `reference/niagara2/themeIQVision-ux/less/` (source material only; the application does not load LESS at runtime):

- `palette.less`
- `fonts.less`
- `mixins.less`
- `contextMenu.less`
- `hx.less`

These retain the archive's original selectors, variables, font-face declarations, pathbar rules, outer/inner content geometry, property-sheet styling, context-menu hover behavior, and control states. They are kept as source references rather than rewritten CSS approximations. The compiled browser stylesheet remains a separate port and still needs an asset-complete visual comparison against Niagara 2.


### View-tab lifecycle port — 2026-12-29

The browser shell now has a source-shaped view-tab controller based on the verified
`BViewTabbedPane` contract:

- tabs are keyed by provider-supplied source IDs; the shell does not invent an initial tab;
- each tab retains title, ORD/path label and modified state;
- activating a tab restores its provider-rendered view content and updates the path bar;
- closing the active tab selects the preceding remaining tab, or clears the view host;
- drag/drop reorders existing tabs without changing their identities;
- modified-state changes update the tab marker;
- the browser adapter is exposed as `window.AvicWorkbenchViews` with `open`, `close`,
  `activate`, `reorder`, `setModified`, `getTabs`, and `getActive`.

This completes only the browser-side tab lifecycle boundary. The Station view provider,
view-type resolution, dirty-state persistence/save commands, permission checks, and
live BViewTab parity still require implementation and source-backed integration tests.


### Path bar lifecycle port — 2026-12-29

The browser adapter now represents the Niagara path bar as an ordered list of source
path agents. Each segment preserves its Niagara path kind, label, ORD and source ID.
Segments are rendered as individually navigable controls; selecting one emits
`avic:path-navigate` with the selected segment and the truncated path. ORD submission
is exposed through `window.AvicWorkbenchPath.submitOrd` and emits
`avic:path-ord-submit` for the Station adapter to resolve.

Public adapter:
- `window.AvicWorkbenchPath.set(pathSegments)`
- `clear()`, `get()`, `submitOrd(ord)`
- Navigator selection can supply authoritative `pathSegments`; unknown node types do
  not get coerced into invented Niagara path-agent kinds.

This is the HTML-side interaction contract only. The Station resolver, exact Niagara
ORD parser/encoder, path-agent editing history, and live Station navigation remain
unconnected and require source-backed integration tests.


### Navigator controller port — source-verified against `workbench-wb.jar`

Inspected the actual class signatures and bytecode in `niagara2.zip`:
- `BNavTree` extends `BTree`, implements `NavListener`, and exposes selection,
  selection-parent, readonly, expansion-to-ORD/nav-node, NavEvent and transfer operations.
- `NavTreeNode` obtains display text, icon and child existence from `BINavNode`
  (`getNavDisplayName`, `getNavIcon`, `hasNavChildren`). Child nodes are
  materialized lazily by `getNavChildren` when the node builds its children.
- `NavTreeController` resolves the selected node's `getNavOrd()` and sends it
  to `BWbShell.hyperlink`. Double-click uses the input event in `HyperlinkInfo`.
  The controller also delegates the context menu to `NavMenuUtil.makeMenu` and adds
  a Refresh command for a single selected node.
- `NavTreeNodeRenderer` owns source-derived foreground, background, selection colors
  and icons; `NavTreeSelection` is a distinct selection implementation.

HTML port in this branch:
- Navigator row selection emits `avic:navigator-activate` with the original node ID and ORD.
- Double-click emits the same navigation contract with source `double-click`.
- Expanding an unloaded node emits `avic:navigator-children-needed`; lazy child
  results enter through the normalized `children-loaded` event.
- Expand All requests unloaded descendants as each parent reports its children.
- Arrow Up/Down/Left/Right and Enter/Space keyboard handling is implemented.
- Right-click emits `avic:navigator-context` with node, selected IDs and readonly state;
  the actual Niagara menu command provider is not yet connected.
- Node model now retains explicitly supplied `pathKind` and `pathSegments`
  instead of dropping those fields during validation.

The live `BINavNode` provider, Niagara NavEvent transport, exact `NavMenuUtil`
  command set, drag/drop transfer semantics, renderer color/icon resolution and multi-select
  behavior still require further source-backed implementation and Station integration.

- The browser Navigator adapter also exposes `getSelectionParent()`, `setReadonly(value)`
  and `getReadonly()`, matching the corresponding `BNavTree` contract surfaces.

### Navigator selection and context menu — source-backed continuation

Further bytecode inspection established the exact selection/menu boundary:
- `NavTreeSelection.getSubject()` creates a `NavTreeSubject` from the complete selected
  node array and the clicked node.
- `BNavTree.getSelectionParent()` returns a parent only when every selected node has
  the same parent object; otherwise it returns null.
- `NavTreeController.makePopup()` calls `NavMenuUtil.makeMenu(widget, subject)`.
  `NavMenuUtil.makeMenu(widget, Subject)` builds each selected object's menu through
  `BNavMenuAgent.makeFor(object).makeMenu(...)` and merges compatible command IDs/classes.
- For exactly one selected node, the controller adds a separator (when needed) and a
  `Refresh` command. That command invokes `NavTreeNode.refresh()` and `resetSession()`.

Browser-side changes in this branch:
- Ctrl/Meta toggles individual rows; Shift selects a visible contiguous range; selection
  state is retained in the Navigator model and reflected in `aria-selected`.
- The context request carries the selected source node records, clicked node, ORD,
  readonly flag and pointer coordinates. It is dispatched at document level so it
  survives a row rerender caused by right-click selection.
- Context menu contents are not hardcoded: the Station adapter supplies the normalized
  `items` returned by its `BNavMenuAgent` equivalent through
  `window.AvicWorkbenchNavigator.showContextMenu({targetNodeId,items},{x,y})`.
  Provider command IDs are sent back as `avic:navigator-command`.
- The exact single-node `Refresh` entry is added by the browser controller and emits
  `avic:navigator-refresh`; the Station adapter must perform the refresh and return
  the updated child snapshot/events.

The menu provider, command execution, Niagara Subject merge rules and NavTreeNode
refresh implementation still need the Rust Station adapter. This branch now exposes
the UI contract but does not claim that provider-backed commands execute yet.

### Navigator refresh and child reconciliation — HTML port

Direct bytecode inspection of `NavTreeNode.refresh(boolean)` established that refresh
does not simply clear the child cache. It obtains the current `BINavNode.getNavChildren()`
list, matches existing child nodes by source-object identity, remaps retained nodes,
creates nodes for new children, removes stale nodes from the model/ORD index, and
replaces the parent's ordered child list. `NavTreeNode.resetSession()` is a separate
operation: it walks to the enclosing Fox session and records user activity.

The browser port now follows that distinction:

- `refreshNode(nodeId)` preserves the current tree and emits
  `avic:navigator-refresh` with source node ID, ORD and session generation.
- The Station adapter must perform the authoritative source refresh and return the
  refreshed child list through `children-loaded`.
- Child reconciliation preserves the cached descendants and loaded/expanded state of
  children whose source IDs remain stable, updates their source metadata, reorders them
  to match the returned source order, and removes stale subtrees and ORD-index entries.
- A full Navigator session reset increments the generation. Events carrying a different
  generation are ignored so delayed updates cannot mutate a replacement session.

This corrects the earlier browser approximation: Refresh no longer discards a node's
children before the Station has returned the authoritative refreshed list. The Rust
Station adapter and live navigation transport remain to be connected.


### NavEvent dispatch semantics — verified from bytecode

The five source `NavEvent` IDs are dispatched by `NavTreeModel.navEvent`:
1. added
2. removed
3. renamed
4. reordered
5. replaced

The inspected implementations establish these distinctions:
- **Added:** resolve the parent by `parentOrd`, fetch the child by `newChildName` from the parent's live `BINavNode`, create a node through `makeNavTreeNode`, then append it.
- **Removed:** resolve the parent, find the already-materialized child by `oldChildName`, then remove that child and its subtree from the model/ORD map.
- **Renamed:** resolve the parent and call `refresh(false)` on that parent.
- **Reordered:** resolve the parent and call `refresh(false)` on that parent.
- **Replaced:** only reconcile when the parent's child array is already materialized; resolve the replacement using the old child name, then remove, replace, or append according to whether the old and new child nodes exist. The `close` facet collapses the replaced child before replacement.

The HTML adapter was corrected for the verified rename/reorder distinction: these events no
longer locally rename or move a row. They request an authoritative reload of the parent
children through `avic:navigator-children-needed`, matching the source parent's refresh
path. This requires the Station adapter to return the current child list; no client-side
guess is made about the renamed label or final order.

### Navigator pointer activity — HTML port

`NavTreeController.mousePressed()` invokes `NavTreeNode.resetSession()` for the clicked Navigator node. The inspected `resetSession()` implementation records user activity on the enclosing Fox session; it does not invalidate or clear the node's children. The browser now forwards Navigator row pointer-down as `avic:navigator-session-activity` with node ID, ORD, session generation and pointer metadata. The Station adapter must translate this into the corresponding session activity operation. No child-cache mutation is performed in the browser.

### Navigator controller activation — HTML port

Bytecode inspection of `NavTreeController.doSelectAction()` shows the source action expands the selected node, obtains its `BINavNode` ORD, and calls `BWbShell.hyperlink()` with the default hyperlink action. The HTML port now exposes `AvicWorkbenchNavigator.doSelectAction(nodeId)` and emits `avic:navigator-activate` only for an explicit activation action. When the activated node has children, it is expanded and lazy child loading is requested before the ORD activation event is emitted. Keyboard Enter and row double-click use this activation path; ordinary single-click remains selection-only. This avoids treating selection as navigation, which would diverge from the source controller.

The `avic:navigator-activate` event is a Station integration contract, not proof of a connected hyperlink/session implementation. The Station adapter must resolve and execute the ORD navigation and return resulting view/navigation state.

### Navigator node admission and renderer state — bytecode port

`NavTreeModel.makeNavTreeNode(parent, navNode)` was inspected directly. It applies two source filters before constructing a `NavTreeNode`:

- When the parent node's `BINavNode` is the `BLocalHost` singleton, the candidate child's ORD is checked with `WbMain.isKioskAccessible`; inaccessible nodes are not materialized.
- When the candidate is a `BComponent`, the source checks its parent and property-in-parent and omits the node when `Flags.isHidden(parent, property)` is true.

The HTML model now carries explicit provider metadata for these source decisions (`isLocalHost`, `kioskAccessible`, `hiddenSlot`) and applies the same admission boundary on child attachment, child refresh and replacement. The Station adapter must supply these facts from the resolved Niagara-equivalent object/property metadata; the browser does not infer them from labels or types.

`NavTreeNodeRenderer` bytecode also establishes that a pending-move `BISpaceNode` uses the fixed cut foreground brush RGB(100,100,100), while `isDragOver` selects the Workbench theme's drop-OK foreground and background for normal and selected rendering. The HTML renderer now carries `pendingMove` and `dragOver` flags from provider snapshots. Pending-move text uses the verified RGB value. Drag-over colors remain theme-provider CSS variables; no substitute color is asserted as the Niagara theme value.

### Additional BNavTree and NavTreeController surfaces

The HTML Navigator adapter now exposes source-shaped selection APIs (`getSelectedObject`, `getSelectedObjects`), a focus operation, and `expandToOrd(baseOrd, ord)`. The last emits `avic:navigator-expand-to-ord`; the Station adapter must resolve the base ORD and target ORD, expand the corresponding path and return authoritative Navigator state. Session activity is also forwarded for pointer-down, viewport pointer movement across rows, and focus changes, corresponding to the inspected `mousePressed`, `pulseViewport` and `setFocus` hooks. These events are contracts only until the Station session adapter is connected.

### BPathBar and BPathBarTextField — source-backed HTML port

The `BPathBar` source exposes the active `BViewTab`, navigation root, path buttons, text field, NavFile restriction and optional view menu. `update(BViewTab)` rebuilds the visible path from the active view rather than treating the path as an independent static label. Each `BPathBarButton` owns its text/icon, reset value, command and optional menu controller; its menu is a hierarchical navigation menu, not a generic dropdown.

`BPathBarTextField` is the editable ORD navigation field. Its source key filter accepts ORD start/part characters, Backspace/Delete and Ctrl+V. It resolves submitted ORD values through the shell hyperlink path. Its suggestion list is populated from Workbench navigation history: entries whose ORD contains the typed prefix are offered, and the popup is capped at ten visible rows. The HTML port now provides an edit mode, ORD submission event, recent-ORD datalist and keyboard navigation through the current session's recent ORD list. The Rust Station adapter must still resolve submitted ORDs and supply the persistent Workbench history; no server resolution is faked in the browser.

### BConsole, BConsoleEntry and BConsoleBuffer — source-backed HTML port

The source `BConsole` owns a prompt, command entry, output buffer, NShell, command history and execution callback. `exec()` appends the prompt and command to the buffer, updates history, clears the entry, scrolls to the end and dispatches execution; `kill()` is a separate operation. `BConsoleEntry` handles command-entry key events, while `BConsoleBuffer` owns line rendering, file/ORD line metadata and line hit testing.

The HTML shell now has a dedicated console command entry. Submitting a command appends the prompt line and emits `avic:console-exec`; it does not claim that a shell executed the command. History follows the inspected source ordering: duplicate commands are removed before the new command is appended, Up/Down navigate the command list, and the browser-side history is bounded to 100 entries. `cls`/clear presentation is exposed through the console API, while Kill emits `avic:console-kill`. Rust must connect these events to NShell-equivalent execution, output callbacks, status, buffer/file/ORD hyperlink metadata and process termination. The console entry stays disabled until the Station adapter calls `AvicWorkbenchConsole.setConnected(true)`.

### BMiniTabbedPane — source-backed tab-strip continuation

`BMiniTabbedPane` computes tab label geometry and horizontal offset, tracks left/right navigation availability when labels exceed the available width, and selects child panes from the tab strip. The HTML tab strip now uses a horizontally scrollable tab viewport with Niagara-style left/right overflow controls, active-tab visibility, keyboard Left/Right/Home/End navigation, Delete/Ctrl+W close, and middle-click close. Tab content, modified state and lifecycle still come from the Station/view provider; this UI work does not invent a default view or claim full `BViewTabbedPane` renderer parity.

### BViewTabbedPane and BViewTab — additional source-exact behavior ported

The BViewTabbedPane constructor disables the single-tab display and full pane border, installs its Support tab policy, creates an initial BViewTab, and installs the shell's closeTab command as the tab control. getTabs() enumerates the pane's dynamic BViewTab properties in property order. getModifiedTabs() includes only tabs whose view exists and reports isModified(). tab() returns the selected label pane.

Selection calls the base tab-pane selection behavior, then updates the selected tab's shell state, active view and undo manager. selectNextTab() and selectPrevTab() wrap at the ends. removeTab() rejects a tab not parented by this pane; when removing the selected tab it selects the previous tab first, then removes the property. Middle-button press closes the tab under the pointer. Drag start records the tab under the pointer; dragging across another tab swaps their dynamic-property positions, suppressing repeated swaps over the same target for one second. Release clears the dragged-tab state.

The HTML view-tab adapter now mirrors the wraparound selection, previous-tab selection before close, a pane-level close-current-tab control, middle-click close and one-second same-target drag-swap suppression. Reorder notifications expose the new ordered IDs to the Station adapter. The browser does not claim to mutate Rust Station properties; the adapter must persist the order.

BViewTabbedPane.toTabName(ord,target) first asks a navigation target for its display name using tabName=true and the ORD facets. If no target name is available, toTabNameFromOrd uses the last ORD query, except that a trailing ViewQuery is skipped and its view-id suffix after the colon is retained as a fallback name. Names longer than 25 characters are rendered as three dots plus the last 25 characters. The HTML adapter accepts a source-resolved navDisplayName; its fallback ORD parsing is intentionally limited to the string ORD shape and must be replaced by the Station-provided Niagara-resolved name for full parity.

When the selected tab has a fault, the source paints a warning icon and message inside a translucent white rectangle with a black border, inset 10 pixels from the pane edge. The HTML view host now renders a corresponding fault overlay from the tab's supplied fault string. The fault icon artwork itself still requires exact mapping to the Niagara module://icons/x32/warning.png asset.

### BViewTab lifecycle and WbHistory — bytecode findings and HTML adapter

BViewTab owns its own WbHistory, Ord, resolved OrdTarget, view agent/list, path-bar agents, BWbView, UndoManager and fault. Its display name is the BLabel text. updateOrd stores the ORD, parses it, updates the last path-bar agent with the final OrdQuery, then calls updateShell. updateShell only affects the shell when this tab is currently selected: it updates WbCommands, BWbPane, installs this tab's UndoManager and binds the undo/redo toolbar and menu commands to that manager.

When a view tab is selected, BViewTabbedPane first performs base selection, calls updateShell, then calls BWbView.prime() if a view exists. BViewTab.fireActivated invokes the view's framework activation hook 401 and activated(); fireDeactivated invokes framework hook 402 and deactivated(). Closing first asks BNiagaraWbShell.confirmHyperlink(tab); cancellation leaves the tab intact. On acceptance it clears the view hyperlink cache, removes the tab's Fox activity notification listener, deactivates the view and removes the tab. stopView additionally clears ORD/target/view/agent/agent-list, resets hasParent and discards all UndoManager artifacts. Proxy-session notification is forwarded to shell.notifyTimeout(tab, session).

The browser adapter now emits explicit avic:view-lifecycle events on real tab transitions, calls optional view onActivate/onDeactivate hooks, preserves a rendered DOM view node between tab switches instead of cloning it, supports a synchronous beforeClose veto and a cancelable avic:view-tab-before-close event, and emits avic:view-tab-stopped after removal. These events are integration boundaries, not claims that Rust currently owns a resolved OrdTarget, Fox session, view agent, UndoManager or dirty-view confirmation. The Station/view adapter must implement those services and supply the actual view renderer.

WbHistory is per BViewTab. Its navigation list has a fixed capacity of 50; append truncates forward entries, appends the new ORD, and when full shifts the oldest entry out. back/forward move the current index and return the selected ORD; their enabled state is current >= 1 and current < count - 1. Append avoids duplicate current entries. Each tab also updates the shell-wide recent list: existing ORD is removed then inserted at index zero; otherwise a new entry is inserted at zero, dropping the oldest when the list already contains 50. recentTouch performs the same move-to-front for an existing ORD. Entry names are derived by WbHistory.toName, not by arbitrary UI labels.

The HTML adapter now provides a 50-entry per-tab ORD history, truncates forward history on new navigation, moves the global recent ORD list to most-recent-first order, and emits avic:path-history-navigate and avic:path-history-changed for the Station resolver. The current browser recent list is session memory only; Niagara's load/save persistence and the full BOrd parser/name resolver remain to be implemented in Rust. Back/Forward must navigate by resolved ORD through the Station adapter rather than mutate the tree locally.

The tab adapter's Back and Forward toolbar actions now call the active tab's WbHistory cursor; Next Tab and Previous Tab use the source wraparound behavior; Close Tab and Close Other Tabs route through the same guarded close path. The pane-level Close Current Tab control is disabled at one or zero tabs, matching the source command enablement rule (the source still permits the per-tab middle-button close path). The view tab keeps one rendered Node instance and detaches/re-attaches it across selection, preserving view-local DOM state and listeners; cloning the node was removed because it does not preserve the live Niagara view lifecycle or object identity.

### BPathBar / BPathBarAgent / BPathBarButton — full bytecode pass

Inspected the complete method bodies for BPathBar, HostController, ViewController, AgentController, EditPathCmd, BPathBarButton, BPathBarAgent, BPathBarGridPane, PathBarHyperlinkCommand and BPathBarTextField. This pass records the actual source contracts:

- BPathBar.update(tab) lazily resolves the profile's navRoot ORD once, stores the active tab and clears the old button list. If the tab has no resolved target or its pathBarAgents are null, setToError displays the error icon and current ORD. A resolved view adds a separate view-agent button, using AgentInfo display name/icon, a pin arrow and ViewController; showViewMenu can suppress that right-hand button.
- Path agents are visited in their original order. When navRoot is not BNavRoot, the source walks each agent's nav-parent chain and omits agents not descended from that root; a parent-chain failure aborts the remaining update. restrictToNavFile omits BISession agents. With the compact-icons theme, the first agent has no icon and later agents use the vertical separator asset; otherwise each uses its agent icon.
- If an agent resolves to the configured nav root, the root button is not a hyperlink: depending on restrictToNavFile and whether the node is BNavFileNode, it gets an AgentController menu/pin arrow or is disabled. Other agents with a non-null ORD get PathBarHyperlinkCommand. Under restrictToNavFile the first agent receives HostController, later eligible nav-file agents receive AgentController, and ineligible agents are disabled. An empty resulting button list falls back to setToError.
- HostController enumerates BNavRoot children as host submenus. Each host submenu lists that host's navigation children, then appends BCnxHandler connection commands (with a separator when child entries exist). The source also appends its host-level commands after these entries. AgentController lists up to 30 immediate nav children, then creates nested “More” submenus in chunks of 30, and appends the agent's own commands after a separator. ViewController delegates to NavMenuUtil.makeViewsMenu(target object, current ORD).
- PathBarHyperlinkCommand defaults to replace mode; BPathBarButton changes it to newTab when Control is held. A button with a menu controller opens its menu when the menu-arrow hit area is pressed; if it also has a command, pressing the main area still invokes that command. Menu close resets hover/down state. BPathBarGridPane enters edit mode when its grid area is pressed. EditPathCmd invokes BPathBar.enterEditMode.
- BPathBarAgent stores base ORD, final OrdQuery and resolved object. If a resolved object is a BINavNode, its icon/text come from getNavIcon/getNavDisplayName and its command ORD comes from getNavOrd; otherwise icon comes from BObject.getIcon, text from query.toString and command ORD is base+query (or query-only for a null base). getChildren returns nav children only for a resolved BINavNode; getCommands returns null; explode returns itself.
- BPathBarTextField starts with the active tab ORD. Enter treats any text containing a colon as an ORD; otherwise prefixes `http://`, then appends `.com` unless the resulting text contains a dot or matches `http(s)://localhost`. A valid ORD is sent to shell.hyperlink and the active view is asked for focus. Recent suggestions come from the shell-wide WbHistory recent list; matches use substring search, the typed prefix is the first suggestion, and the first ORD beginning at index zero can be inserted as completion except on Backspace/Delete/no-key events. The popup is capped at ten list-row heights. Escape/cancel returns focus to the path bar; losing focus outside the suggestion popup exits edit mode and rebuilds the active tab's path bar.

The HTML port now preserves agent identity, icon, enabled state, ORD, menu kind, menu entries/groups, root/session filtering and command mode in validated path data. It renders separate main and menu-arrow hit areas, dispatches provider-backed hyperlink/menu events, supports host/view/agent menu categories and groups child entries in batches of 30, displays unresolved ORD state, and applies the source text-field URL normalization and recent-ORD matching. The source's dynamic navigation tree, host connection commands, NavMenuUtil view discovery and BOrd resolver remain Station/provider responsibilities; no client-side fake menu contents or fake resolution are generated. A menu event with no supplied entries emits avic:path-menu-needed so the Station can return authoritative commands.

A final layout correction in this pass keeps the view-agent button in BPathBar's separate right-hand slot, not appended to the navigation-agent chain. The center chain and right view control are updated independently, and `showViewMenu=false` disables/suppresses the view menu as in the Java source. An empty agent array with a resolved target now enters the source error state rather than rendering a misleading empty breadcrumb. The path model also retains BPathBarAgent's base ORD, query and resolved-object type so the Station adapter can reproduce the distinction between navigation-node ORD and base-plus-query ORD.


### Desktop theme correction — default Palladium source

The archive's `bajaui-wb.jar!/com/tridium/ui/theme/Theme.class` calls
`installDefaultTheme()`; for non-touchscreen Workbench this selects
`com.tridium.ui.theme.palladium`. The HTML shell had incorrectly applied the
separate `themeIQVision-ux.jar` HX palette (orange menu, charcoal context menus,
rounded gray outer canvas) to the desktop Workbench.

The desktop stylesheet was consolidated around the actual Palladium defaults
read from `PalladiumWidgetTheme` and related classes:
- font defaults: 11pt SansSerif; fixed-width console font: 12pt monospaced;
- window background `#eee`, control background `#ccc`, shadow `#666`,
  highlight `#fff`, foreground `#000`, auxiliary/header `#999`;
- selection background `#669`, selection foreground `#fff`;
- drop-OK background `#21a121`;
- PathBar background `#a4a098`, white foreground, black shadow;
- MenuBar item insets 2/7, MenuBar outer insets 1, Menu padding 3,
  MenuItem insets 2/14/2/22, Toolbar insets 1, Tree insets 2/4 and
  9x9 expander, TabbedPane tab insets 5 and content insets 2.

This removes the IQVision orange/dark-HX presentation from the desktop shell.
The HTML layout is still a web port, not a pixel-certified screenshot clone;
the remaining desktop window/pane behavior and every icon mapping require
continued component-by-component source verification.


### Navigator icon resource resolution — source URI preservation

The Navigator renderer now preserves a Station-supplied Niagara `module://` icon URI
and maps it to the matching extracted icon resource path without changing its
module-relative suffix (for example `module://icons/x16/device.png` maps to
`assets/niagara/icons/x16/device.png`). Plain resource basenames are resolved
against the source `icons/x16` directory. Missing resources leave the icon cell
empty and expose `data-icon-missing` on the row; the renderer no longer prints
an icon name as fake artwork. The existing icon bundle in this branch is still
a subset of `icons-ux.jar`; full object coverage requires adding the remaining
source resources and the corresponding Niagara component-to-icon metadata.


### WbCommands menu construction — conditional source model

Reconstructed the menu model from `workbench-wb.jar!/com/tridium/workbench/shell/WbCommands`:
- Main menu insertion order: File, Edit, Search, Bookmarks, Tools, Window, Help.
- File > Open contains Open ORD, Open File, Open Directory; Open Query and Find Stations
  are only inserted when the profile can hyperlink `local:|fox:` or `local:|foxs:`.
  Connection-specific commands are inserted between the standard Open entries and Find Stations.
- File menu New Window, Close, Exit are omitted in kiosk mode. FIPS restart command
  switches based on the active FIPS state; Log Off remains before the non-kiosk Close/Exit.
- Bookmarks is a dedicated dynamic `BBookmarkMenu`, not a static empty placeholder.
- Tools contains Options followed by dynamically installed tools allowed by the profile.
- Window adds Sidebars only when the profile has sidebars, then Path Bar Uses Nav File,
  Active Plugin, Hide Console, Console and Kill Console.
- Edit, Search and Help preserve the source item order and separators.

The browser now exposes `AvicWorkbenchMenus.applyProfile(profile)` for the Station/profile
adapter to supply these source conditions and dynamic commands. Until that adapter supplies
the profile, only the conservative non-kiosk/default menu is shown; no fake dynamic entries
are synthesized. Commands without a connected Station handler remain command-provider
actions rather than being represented as successfully executed.


### BBookmarkMenu dynamic structure and enablement

Verified against workbench-wb.jar!/com/tridium/workbench/bookmark/BBookmarkMenu and workbench-wb.lexicon:
- Add to Bookmarks (bookmark.add) is enabled only when the shell has an active ORD target.
- Bookmark All Tabs (bookmark.addAll) is enabled only when there is more than one view tab.
- Manage Bookmarks (bookmark.manage) is always present.
- A separator follows these commands; then root bookmark folders and bookmark entries are appended in persisted order. Folders recursively contain nested folders/bookmarks.
- Exact labels from the archive lexicon: “Add to Bookmarks”, “Bookmark All Tabs”, “Manage Bookmarks”.

The browser menu model now reproduces this fixed prefix and accepts persisted bookmark folders/entries plus active-target/tab-count state through AvicWorkbenchMenus.applyProfile. The actual add/manage/open operations still require the Station/bookmark provider.

### Component Navigator context-menu construction — bytecode verified

 BComponentMenuAgent.doMakeMenu was inspected from workbench-wb.jar. The menu is not a universal static list: its shape depends on the selected object, component space, permissions, read-only state, and Workbench mode.

- A BComponentSpace selection is normalized to its root component before commands are constructed.
- For non-memory BOG components, the provider first adds Views and Actions submenus, then a separator.
- Write capability is checked using adminWrite permissions and the component-space read-only flag.
- Tool-space components take a restricted branch that adds Find.
- A read-only object in the configured restricted mode receives the copy-only branch.
- The memory-BOG branch builds New, Edit Tags, Cut, Copy, Paste, Paste Special, Duplicate and Delete; then link commands (Link Mark/From/To), relation commands (Relation Mark/Relate From/To), Rename, Set Display Name, Reorder, Composite and Export, with separators matching the source construction.
- The normal writable branch uses the corresponding permission-gated component commands and adds Find in its source-defined position.
- Registered BIComponentMenuDecorator agents decorate the resulting menu after the standard commands are built.

NavMenuUtil.makeMenu(widget, Subject) calls the selected object's BNavMenuAgent for each selected object. Multi-selection menus are merged by matching component names and exact component classes; action commands survive only when their Command.merge operation returns a compatible command. Consecutive separators are removed after the merge. The browser must therefore not concatenate arbitrary menu arrays or assume that a command valid for one selected object is valid for a mixed selection.

The HTML renderer now preserves provider-supplied context-menu icons (module://... or Niagara x16 icon names), shortcut labels, nested submenus, disabled state and separators. It continues to delegate the authoritative command list and permission decisions to the Station provider; the client does not fabricate component commands.


### File, Session and Host Navigator agents — bytecode verified

The remaining built-in navigation agents in `workbench-wb.jar` were inspected. Their menus are object-specific and are not interchangeable with the component menu:

- **BFileMenuAgent** resolves a selected scoped file-space to its file in the current session; a plain file-space resolves its root (`^`); a file selection is used directly. The menu begins with the Views submenu. A directory adds the New submenu only when it is writable (subject to the source `workbench.disableIfNoPermission` setting). A separator precedes the standard file edit commands. For a local-store directory, another separator and Find Files are appended.
- File edit-command eligibility is derived from two flags: read-only file and root/drive-root path. Cut, Copy, Paste, Duplicate and Delete are added only for a transfer-capable widget; Rename is added separately. The command implementations perform the final permission/clipboard checks. New contains New Directory followed by the entries discovered from `file:!defaults/workbench/newfiles`; these are source-provided templates, not a hard-coded list.
- **BSessionMenuAgent** adds Views and a separator only when the session is connected, then always adds Connect, Disconnect and Close. If the session exposes the `spy` navigation child, a separator and a hyperlink to that Spy Space follow. Disconnect confirmation is source-localized and has distinct one-item and batch forms; the confirmation path also checks the save-before-disconnect preference.
- **BHostMenuAgent** adds Disconnect, Close, a separator, then the host's dynamic connection commands from `BCnxHandler.getCnxCommands`.
- **BLocalHostMenuAgent** is intentionally different from the generic host menu: Disconnect, separator, dynamic local-host connection commands, separator, then the Spy Space hyperlink. It does not add the generic Host Close command.
- These agents create commands against the selected Niagara object and current Workbench widget. The browser implementation must receive the resolved menu from the Station/provider adapter, including localized labels, icons, enablement and dynamic connection/template entries. It must not infer that a disconnected session has Views or synthesize connection commands.

This pass records the recovered source behavior only. It does not claim that the corresponding Station-side menu providers or file/session operations are already implemented in the HTML client.


### Icon resource audit — full archive inventory

The `icons-ux.jar` in the supplied `niagara2.zip` was extracted and every PNG was checked by its actual pixel dimensions. The archive contains **733 PNG resources exactly 16×16 px** (plus larger and special-purpose resources). These 733 icons are distributed across the Workbench resource families, not just the top-level `x16/` folder:

| Source folder | 16×16 resources |
|---|---:|
| `x16/` | 390 |
| `x16/alarm/` | 6 |
| `x16/badges/` | 39 |
| `x16/charts/` | 6 |
| `x16/control/` | 11 |
| `x16/control/logic/` | 10 |
| `x16/control/math/` | 17 |
| `x16/control/util/` | 9 |
| `x16/files/` | 22 |
| `x16/job/` | 4 |
| `x16/navOnly/` | 47 |
| `x16/r2/` | 46 |
| `x16/shapes/` | 30 |
| `x16/unused/` | 25 |
| `x16/views/` | 16 |
| `x16/whiteIcons/` | 6 |
| `x16/widgets/` | 49 |
| **Total** | **733** |

The source-relative folder is significant: names such as `x16/badges/edit.png` must not be flattened to `badges/edit.png`. The client icon URL resolver was corrected to preserve the complete path following `module://icons/`, including nested directories, and to resolve plain basenames under `x16/`. This fixes resource lookup without renaming or substituting the source artwork.

The audit is not a claim that all 733 binary resources have been committed to the branch. The current checked-in icon directory remains incomplete; the next asset pass must copy the original pixels and paths, then verify every source entry against the checked-in manifest. No lossy recoloring, redrawing or invented icon substitutions are acceptable.


### Palladium Workbench profile menu bar — CSS source port

The `bajaui-wb.jar` resource `rc/fx/theme.css` defines the desktop Palladium profile menu-bar container with a vertical gradient from `#686868` to `#929292`, layered over the body color using background insets `0, 1 0 1 0`. The web shell maps that container to `#menu-bar-profile-background-container` and reproduces the two-layer background; the foreground/profile nodes remain transparent. This is a desktop Workbench theme rule, not the separate IQVision HX web theme.
