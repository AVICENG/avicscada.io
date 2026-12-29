# Niagara Workbench UI source map

Reference archive: `niagara2.zip` (148 entries; 147 JAR files; ZIP integrity verified).

## Primary UI modules inspected

- `workbench-wb.jar`: 1,332 entries, including 1,234 Java classes, Workbench module metadata, command JavaScript, and splash/about/error resources.
- `bajaui-wb.jar`: 818 entries, including 738 Java classes, menu/profile styling, keyboard and number-pad XML, and UI icons.
- `hx-wb.jar`: 237 entries, including 196 Java classes, the HTML5 HX tree implementation (`javax/baja/hx/tree/tree.js`), table view scripts, and container CSS.
- `themeIQVision-ux.jar`: 38 entries, including FX/HX/UX CSS, LESS sources, Source Sans Pro font files, sprite resources, and theme metadata. This is a supplied Honeywell/Trend theme, not assumed to be the default Tridium Workbench theme.
- `icons-ux.jar`: 822 entries, predominantly Niagara UI icon resources.

## Current HTML5 reconstruction structure

- Window/title bar, application menu, toolbar, quick search.
- Navigator with Tree/Search/History tabs and a nested station tree.
- Resizable Navigator and console splitters.
- Center workspace with path bar, document tabs, station overview and object-view host.
- Bottom console and status bar.

## Porting rules

This is a behavior-oriented HTML/CSS/JavaScript reconstruction. Java classes are being inspected as reference contracts; Java/JVM code is not copied into AVIC. The current view placeholders are intentionally marked as unimplemented until their source class behavior and Station APIs are mapped. No Python runtime, scripts, tests, or dependencies are introduced.


## Verified Workbench class contracts (javap inspection)

- `BNavTree` extends the generic tree and implements `NavListener`; it exposes selected object(s), selection parent, read-only state, expansion to an Ord/nav node, start/stop lifecycle, nav-event handling, transfer/drop, duplicate, delete and rename operations.
- `NavTreeNode` exposes its underlying nav node, text, icon, child count, lazy child construction, expansion notification and refresh/reset-session behavior. This means the Navigator must be model-backed and update from navigation events; a fixed static folder list is only a shell fixture.
- `NavTreeModel` maintains an Ord-to-node map and handles added, removed, renamed, reordered and replaced navigation events.
- `NavTreeController` owns selection, mouse/key handling, popup menu creation, double-click behavior and focus management.
- `BPathBar` is a navigation path control with breadcrumb buttons, editable path field, view menu, optional NavFile restriction and progress rendering.
- `BConsolePane` is a dedicated Workbench pane backed by a console buffer and current console entry.
- `WbCommands` builds the menu bar and toolbar and declares command groups for File, Edit, Search, Bookmarks, Tools, Window, Help, tab lifecycle, save/open, navigation history, console, sidebar, and view commands.
- `BNavSideBar` supports a tree selector, new/sync tree actions, saved navigation roots, go-into navigation and bookmark-driven updates.
- Baja UI contracts include `BMenuBar`, `BTree`, `BTreePane`, `BSplitPane` and `BTreeTable`; HX contracts include `Tree`, `TreeModel`, `TreeNode`, `TreeRenderer`, `BHxPathBar` and `BHxPxSplitPane`.

The current HTML implementation is the first structural shell. Model-backed navigation events, exact popup command enablement, real view dispatch, tree persistence, drag/drop, and live console transport remain subsequent porting tasks; they are not represented as complete.

## Theme excerpts

Inspected LESS excerpts are stored under `reference/themeIQVision/excerpts/`. The full authoritative source (including the complete UX stylesheet, CSS, font binaries and sprite assets) remains inside the supplied `themeIQVision-ux.jar`; the checked-in excerpts are explicitly not a complete vendor theme distribution.
