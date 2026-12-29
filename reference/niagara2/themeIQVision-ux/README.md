# Niagara 2 theme source and mapping

Source archive: `niagara2.zip`.

Theme source: `themeIQVision-ux.jar`, module version 1.4.2500.000.
- Palette: `less/palette.less`
- Font declarations: `less/fonts.less`, `less/mixins.less`
- Context menu: `less/contextMenu.less`
- HX layout: `less/hx.less`
- Compiled reference: `hx/theme.css`

The exact palette values are mapped into `styles/niagara2-source-theme.css`.
The original HX expand/collapse image assets are copied under
`reference/niagara2/hx-wb/com/tridium/hx/images/` and used by the ported tree
disclosure controls.

Important distinction: `#ff7800` is used by the supplied IQVision HX HTML5
left-side form rule in compiled CSS; it is not the top Workbench menu-bar color.
The context menu is charcoal `#333333`, white text, 13px SourceSansPro,
6px radius, 0 5px 10px shadow, and 8px 12px padding.

Font WOFF/TTF binaries remain in the source archive; this branch still uses
local Source Sans Pro with system fallback. This is not yet a pixel-verified
full Workbench reproduction.
