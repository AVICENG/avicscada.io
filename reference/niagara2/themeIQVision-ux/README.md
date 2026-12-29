# Niagara 2 theme source and mapping

Source archive: `niagara2.zip`; module: `themeIQVision-ux.jar` (Honeywell IQVision theme).

Verified original inputs extracted from the archive:
- `less/palette.less`
- `less/fonts.less`
- `less/contextMenu.less`
- `less/hx.less`
- compiled `hx/theme.css`, `ux/theme.css`, and `fx/theme.css`

The exact palette is represented in `styles/niagara2-source-theme.css`: white
content, #696f79 HX surround, #105ccd primary selection, #333333 context menu,
and SourceSansPro at 13px for HX. The context menu reproduces the source
padding, radius, shadow, hover colors and disabled color.

The HX theme itself does not define the Workbench application menu bar. Its
menu appearance and command hierarchy must be recovered from Workbench module
resources/classes rather than inferred from the context-menu rules.

The original font binaries are present in the archive under `fonts/`; they
have not yet been packaged into AVIC's local assets. Thus the current UI still
uses the system fallback until that asset-copy step is completed.

This is a partial source-driven port, not a verified pixel-identical clone.
