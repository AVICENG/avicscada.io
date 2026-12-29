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
