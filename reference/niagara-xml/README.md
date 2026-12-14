# Niagara XML reference corpus

Purpose: preserve user-supplied Niagara 4.7 XML descriptors as reference material for AVIC architecture and implementation. These files are evidence/specification, not code to copy or execute.

## Source integrity

Each module has two files:
- `modules/<module>.xml`: the XML document extracted from the browser-rendered text; the XML element content is preserved.
- `source-captures/<module>.source.txt`: the original captured text, including the browser's introductory text where present.

## Imported modules

### `bacnet-rt` (vendor version 4.7.110.26)

Source capture: `source-captures/bacnet-rt.source.txt`

Dependencies (21): `driver-rt`, `history-rt`, `schedule-rt`, `web-rt`, `net-rt`, `backup-rt`, `baja`, `platSerial-rt`, `platform-rt`, `platMstp-rt`, `platBacnet-rt`, `control-rt`, `bql-rt`, `chart-rt`, `gx-rt`, `alarm-rt`, `entityIo-rt`, `serial-rt`, `file-rt`, `query-rt`, `fox-rt`.
### `bacnet-ux` (vendor version 4.7.110.32)

Source capture: `source-captures/bacnet-ux.source.txt`

Dependencies (30): `driver-ux`, `bajaScript-ux`, `schedule-rt`, `web-rt`, `net-rt`, `backup-rt`, `baja`, `platSerial-rt`, `control-rt`, `chart-rt`, `jetty-rt`, `bacnet-rt`, `webEditors-ux`, `gx-rt`, `alarm-rt`, `serial-rt`, `file-rt`, `box-rt`, `fox-rt`, `driver-rt`, `history-rt`, `platform-rt`, `platMstp-rt`, `platBacnet-rt`, `bajaux-ux`, `js-ux`, `bql-rt`, `bajaux-rt`, `entityIo-rt`, `query-rt`.
### `bacnet-wb` (vendor version 4.7.110.26)

Source capture: `source-captures/bacnet-wb.source.txt`

Dependencies (52): `wiresheet-wb`, `bajaScript-ux`, `pxEditor-wb`, `web-rt`, `net-rt`, `template-rt`, `tagdictionary-rt`, `backup-wb`, `control-rt`, `smartTableHx-wb`, `chart-rt`, `neql-rt`, `driver-wb`, `workbench-wb`, `serial-rt`, `file-rt`, `schedule-wb`, `gx-wb`, `platform-wb`, `converters-rt`, `platBacnet-rt`, `bajaui-wb`, `history-wb`, `bql-rt`, `bajaux-rt`, `query-rt`, `search-rt`, `schedule-rt`, `backup-rt`, `baja`, `platSerial-rt`, `nsh-wb`, `wbutil-wb`, `jetty-rt`, `bacnet-rt`, `webEditors-ux`, `gx-rt`, `chart-wb`, `alarm-rt`, `template-wb`, `box-rt`, `fox-rt`, `driver-rt`, `history-rt`, `pdf-wb`, `platform-rt`, `platMstp-rt`, `queryTable-wb`, `bajaux-ux`, `js-ux`, `hx-wb`, `entityIo-rt`.
### `baja` (vendor version 4.7.110.32)

Source capture: `source-captures/baja.source.txt`

Dependencies (0): none declared.
### `bajaui-wb` (vendor version 4.7.110.32)

Source capture: `source-captures/bajaui-wb.source.txt`

Dependencies (7): `gx-rt`, `net-rt`, `baja`, `entityIo-rt`, `file-rt`, `gx-wb`, `fox-rt`.

## Coverage and limitations

This is the first verified import batch, not a claim that every XML ever pasted in ChatGPT has been recovered. Additional XML supplied only as chat text must be recovered from conversation history and added as separate source records. Do not invent missing module descriptors or treat inferred module names as source files.

## Development rule

Before changing a Workbench, editor, driver, runtime, security, history, alarm, schedule, or graphics feature, consult this corpus and update the Niagara-to-AVIC dependency/feature mapping. New AVIC implementation remains Rust + HTML5/JavaScript + C; do not copy Tridium implementation code.

## Provenance

Imported from the user's ChatGPT Library on 2026-12-14. Original library filenames were `Вставленный текст(4).txt` through `Вставленный текст(8).txt`.

## Recovery register — known additional XML from conversation history

The following source items were identified in prior conversation records. They are intentionally listed separately from imported files: **a name in this register does not mean the complete original XML has been recovered or archived**. No synthetic XML placeholders are created.

| Item | Kind | Evidence / provenance | Archive status |
|---|---|---|---|
| `hx-wb` | module descriptor | User-pasted 2026-12-13 06:34 UTC; Tridium 4.7.110.32 | Full source not yet recovered into this branch |
| `html-wb` | module descriptor | User-pasted 2026-12-13 06:37 UTC; Tridium 4.7.110.32 | Full source not yet recovered |
| `bajaui-wb` | module descriptor | User-pasted 2026-12-13 12:53 UTC; full source is in imported `modules/bajaui-wb.xml` |
| `bajaux-rt` | module descriptor | User-pasted 2026-12-13 12:54 UTC and again 17:13 UTC | Full source not yet recovered |
| `bajaux-ux` | module descriptor | User-pasted 2026-12-13 12:55 UTC and again 17:16 UTC | Full source not yet recovered |
| `web-app` (bajaux Servlets) | web application descriptor, not a module | User-pasted 2026-12-13 12:55 UTC; again 17:14 UTC. Includes `WbWebWidgetServlet` and `/webwidget/*` | Full source not yet recovered |
| `js-ux` | module descriptor | User-pasted 2026-12-13 12:58 UTC | Full source not yet recovered |
| `bajaScript-ux` | module descriptor | User-pasted 2026-12-13 13:00 UTC; another paste reported 17:10 UTC | Full source not yet recovered |
| `baseRtsp-rt` | module descriptor | User-pasted 2026-12-13 17:17 UTC | Full source not yet recovered |
| `query-rt` | module descriptor | User-pasted 2026-12-13 16:04 UTC | Full source not yet recovered |
| `queryTable-wb` | module descriptor | User-pasted 2026-12-13 16:07 UTC | Full source not yet recovered |
| `raster-wb` | module descriptor | User-pasted 2026-12-13 16:10 UTC | Full source not yet recovered |
| `control-ux` | module descriptor | Conversation record says user pasted 2026-12-13 12:34 UTC | Full source not yet recovered; source transcript must be rechecked |
| `control-wb` | module descriptor | Conversation record says user pasted 2026-12-13 12:34 UTC | Full source not yet recovered; source transcript must be rechecked |
| `kitControl-ux` | module descriptor | Conversation record says user pasted 2026-12-13 12:36 UTC | Full source not yet recovered; source transcript must be rechecked |
| `kitControl-wb` | module descriptor | Conversation record says user pasted 2026-12-13 12:36 UTC | Full source not yet recovered; source transcript must be rechecked |
| `template-rt` | module descriptor | User-pasted full XML confirmed 2026-12-13 11:41 UTC | Confirmed pasted; raw text not currently retrievable |
| `themeIQVision-ux` | module descriptor | User-pasted 2026-12-13 11:39 UTC; Honeywell.Trend 1.4.2500.000 / Baja 4.4 | Full source not yet recovered |
| `template-wb` | module descriptor | User-pasted full XML confirmed 2026-12-13 11:44 UTC | Confirmed pasted; raw text not currently retrievable |
| `wiresheet-wb` | module descriptor | User-pasted full manifest confirmed 2026-12-13 11:45 UTC; includes dependencies, types, permissions | Confirmed pasted; raw text not currently retrievable |
| `pxEditor-wb` | module descriptor | User-pasted full manifest confirmed 2026-12-13 11:46 UTC; includes dependencies, types, permissions | Confirmed pasted; raw text not currently retrievable |

### Names mentioned in prior analysis but not yet verified as user-pasted source

These must not be silently promoted to source documents: `gx-rt`, `gx-wb`, `kitControl-rt`, `dashboard-ux`, `dashboard-wb`, `search-rt`, `nsh-wb`, `webEditors-ux`, `pxEditor-wb`, `niagaraDriver-wb`, `niagaraSystemIndex-rt`, `systemIndex-rt`, and `systemDb-rt`. Some appear as dependency names or prior assistant summaries only. Verify against original user messages/files before classifying them as pasted XML.

### Recovery policy

1. Preserve every complete user-provided source byte-for-byte where possible; keep the browser's introductory wrapper separately from the extracted XML document.
2. Keep module descriptors, `web-app` descriptors, CSS, screenshots, and other reference materials in separate categories.
3. Record exact source filename/message timestamp and a SHA-256 digest for every recovered source.
4. Extract dependencies, types, agents, permissions, servlet mappings, and module metadata into machine-readable indexes.
5. Never infer a missing XML document from a dependency name or generate a fake descriptor.
6. Mark an item `recovered` only after the complete source has been fetched and committed to this branch.


## Additional recovery pass — 2026-12-14

A recursive Library inventory found 68 items. The four older text captures dated 2026-11-26 and 2026-12-03 are AVIC build/test logs, shell listings, or architecture notes; they do not contain recoverable Niagara module descriptor source. The five 2026-12-13 captures remain the only complete Niagara XML source files found in the Library inventory.

Conversation-history retrieval additionally confirms that complete XML was pasted for `template-rt`, `template-wb`, `wiresheet-wb`, and `pxEditor-wb`. Their raw message bodies are not available in the currently retrievable file/library payload, so they are recorded as confirmed-pasted but not archived. This is deliberately different from a recovered source file. Do not generate substitutes.

The archive currently contains **5 complete module descriptors**. The recovery register tracks additional confirmed or reported source items separately. This count is a count of committed complete source descriptors, not a count of all modules mentioned in dependencies.
