# Niagara 2 source theme mapping

The palette is transcribed from `themeIQVision-ux.jar/less/palette.less` in the supplied `niagara2.zip`. HX surface, path-bar, context-menu and shell rules are mapped from `less/hx.less`, `less/contextMenu.less` and compiled `hx/theme.css`.

- `styles/niagara2-source-theme.css` is the HTML5 implementation layer.
- Original source files remain reference inputs; they are not loaded as product runtime code.
- Exact palette tokens: primary `#105ccd`, secondary `#696f79`, neutrals `#f9f9f9/#ebebeb/#c1c1c1/#a9a9a9/#808080`, selection `#306bc2`, context menu `#333333`.
- Supplied theme identity: Honeywell Trend `themeIQVision-ux` v`1.4.2500.000`; this is not stock Tridium branding.
- SourceSansPro font binaries are present in the theme JAR; the app currently uses local Source Sans Pro with Segoe UI/Arial fallback until the font files are packaged.
