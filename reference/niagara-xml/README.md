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
