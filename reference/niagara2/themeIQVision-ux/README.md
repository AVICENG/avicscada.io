# Original Niagara 2 theme source

Verbatim LESS source extracted from `themeIQVision-ux.jar` in the supplied
`niagara2.zip`: palette, fonts, context menu and HX theme. These files are
kept as reference inputs; AVIC runtime does not load LESS or Java modules.

The module's original compiled HX stylesheet references fonts at
`/module/themeIQVision/fonts/`; the original LESS source has the legacy
`/module/themeZebra/fonts/` path. Asset packaging must preserve the actual
font files and remap this module URL to a local AVIC URL.

This is the Honeywell IQVision theme contained in niagara2.zip. It is not
evidence that the Workbench chrome/menu classes are defined by the HX theme.
