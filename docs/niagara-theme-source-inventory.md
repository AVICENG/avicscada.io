# Niagara theme source inventory — niagara2.zip

This inventory separates the distinct theme systems found in the supplied archive. They are not interchangeable and must not be collapsed into one CSS palette.

## 1. Desktop Workbench / Baja UI theme
Source module: `bajaui-wb.jar`
- `rc/fx/theme.css` — desktop JavaFX theme CSS.
- `module.palette` — Niagara palette definition (Baja object graph).
- Compiled theme implementations in `com/tridium/ui/theme/`: base Theme plus Curium, Palladium and Custom families.
- Relevant desktop controls have separate theme classes: MenuBar, Menu, MenuItem, Tree, TreeTable, TabbedPane, SplitPane, ToolBar, PathBar, PropertySheetTree, Table, ScrollBar and Wiresheet.

This is the source family for desktop Workbench control appearance. The exact active theme must be determined from the Workbench runtime configuration; class names alone do not prove which family is selected.

## 2. Honeywell IQVision HX theme
Source module: `themeIQVision-ux.jar`
- `hx/theme.css`, `ux/theme.css`, `fx/theme.css`
- `less/palette.less`, `less/fonts.less`, `less/contextMenu.less`, `less/hx.less`, `less/ux.less`
- `nss/theme.nss`
- SourceSansPro font resources and image/sprite assets.

This is the IQVision web/HX theme in the archive. It supplies HX/HTML styling and must not be mistaken for the complete desktop Workbench theme.

## 3. Mobile Zebra theme
Source module: `mobileThemeZebra-ux.jar`
- `rc/theme/Zebra.css`
- `rc/theme/Zebra-custom.css`
- `rc/theme/Zebra.min.css`

This is the mobile jQuery Mobile theme. It is not the desktop Workbench skin.

## Reproduction rules
1. Keep desktop Workbench, IQVision HX and mobile Zebra as separate theme targets.
2. Port source values and control metrics; do not infer missing desktop CSS from the IQVision HX stylesheet.
3. For desktop menus/tree/tabs/splitters, inspect the matching Baja UI theme classes and `module.palette`, then reproduce their concrete rendering rules in HTML/CSS/JS.
4. Do not mark pixel parity complete until the same screen, scale, fonts, assets and state have been compared against the reference runtime.
5. Preserve source files as reference material; AVIC runtime remains Rust + HTML/CSS/JavaScript and does not load Java classes or legacy JavaScript.

## Verified source observations
The IQVision NSS source defines Workbench main background as `#696f79`, tree background as `#f9f9f9`, and menu-bar gradient from `#f7f7f7` to `#f4f5eb`. The IQVision HX LESS separately defines the web context menu as `#333333`. These values belong to different controls/contexts and must not be substituted for one another.
