# BACnet consolidation crosswalk — Niagara ZIP → AVIC

**Срез:** 2026-12-20  
**Product integration line:** PR #270, `fix/niagara-web-pages-station-tree-validation-v2`  
**Reference:** supplied Tridium Niagara 4.7 `niagara.zip`, modules `bacnet-rt`, `bacnet-wb`, `bacnet-ux`, `bacnetUtil-rt`.

## 1. Правило переноса

Niagara ZIP является источником поведения, типов, свойств, таблиц, порядка Learn-кандидатов, lifecycle jobs и связей менеджеров. Он не является источником AVIC Java-кода. AVIC реализует собственные Rust contracts/managers/API/Station Runtime и изолированный C BACnet protocol Worker. Rust владеет авторизацией, журналом, canonical Station model, транзакциями и жизненным циклом; C выполняет BACnet wire I/O и bounded decoding.

Не сливать целиком PR #271 в #270: GitHub compare подтверждает общий merge base `91d116967d695d56de89d6d09f4eee169487cd42`, но ветки разошлись (PR #271 branch ahead 1209 / behind 987 относительно #270). Слияние whole-branch потянет две самостоятельные истории и конфликтующие версии Worker/API.

## 2. Niagara manager contracts, перенесённые в продуктовую линию

Четыре ZIP-derived behavior documents уже перенесены в #270:
- `BACnet-Device-Manager.md`
- `BACnet-Point-Manager.md`
- `BACnet-Network-Point-Discovery-COV.md`
- `BACnet-History-Schedule-Alarm.md`

### Device Manager

Niagara HTML5 Device Manager имеет 18 data columns (icon — отдельная UI колонка); classic Workbench имеет 19 data columns с Type. Скрытые поля остаются частью manager model. В #270 обновлён `niagara_manager_contract.rs`:
- descriptor теперь перечисляет все 19 classic Workbench полей: name, type, device extensions, device ID, status, network number, MAC, max APDU, segmentation, vendor/model/firmware/application version, character set, health, enabled, Use COV, max/current COV subscriptions;
- добавлен `BACNET_DEVICE_COLUMN_BEHAVIORS` с Niagara property paths, editable/read-only и hidden-by-default flags;
- добавлен regression test для порядка, скрытых полей и свойств.

Это контракт менеджера, а не утверждение, что все значения уже читаются и редактируются в runtime.

### Point Manager

Niagara Workbench Point Manager имеет 18 data columns. В #270 порядок и field keys выровнены с ZIP:
`path, name, type, out, enabled, object_id, property, index, tuning_policy, data_type, read_status, write_status, device_facets, facets, conversion, read_value, write_value, fault_cause`.

Добавлен regression test точного порядка. Существующий Rust Learn type mapping остаётся в `niagara_bacnet_point_manager_contract.rs`; его кандидаты — выбор инженера, а не доказательство writable capability удалённого свойства.

## 3. Семантика Niagara, которую нельзя потерять при интеграции

### Device discovery

- Who-Is должен учитывать all/selected routed DNETs и optional inclusive device-instance range.
- Сбор I-Am длится весь configured response window; первый ответ не завершает job.
- Duplicate Device Instance сохраняется как отдельная conflict observation, а не перезаписывает существующий device.
- I-Am metadata enrichment читает Object_Name (77), Object_List array index 0 (76), Protocol_Services_Supported (97), Vendor_Name (121), Model_Name (70), Firmware_Revision (44), Application_Software_Version (12).
- Отсутствующие свойства остаются unknown с per-property status.
- Discovery и authorized Station acceptance — разные транзакции.
- Time Synchronization, Change Device ID и Who-Has — отдельные jobs; clock sync не должен запускаться автоматически.

### Point Learn / Point Manager

- Сохранять полный proxy identity: device + object type/instance + property ID + optional array index.
- RPM используется только если remote device объявляет поддержку; fallback — отдельные ReadProperty requests.
- Ошибка одного property/array element не должна терять успешные соседние значения.
- Array index 0 — размер массива; реальные элементы индексируются с 1.
- Homogeneous arrays и heterogeneous arrays нельзя представлять одинаково.
- Learn не должен автоматически создавать Station points.
- Writable type candidate не доказывает writable property.
- Для AnalogOutput/BinaryOutput/MultiStateOutput priority-array behavior отличается от AnalogValue/BinaryValue/MultiStateValue: последним нужен фактический remote Priority_Array check.

### COV и polling

- Point COV state: unsubscribed, polled, COV active, COV pending и polling fallback — разные состояния.
- COV activation требует tuning policy, Use COV, capacity, supported object/property и Present_Value (85) для стандартного point path.
- При отказе SubscribeCOV или исчерпании capacity point остаётся на polling.
- Confirmed и unconfirmed SubscribeCOV/notifications — разные transport paths.
- SubscribeCOVProperty — отдельный сервис от обычного SubscribeCOV.
- Fast/normal/slow polling buckets и forced-read DIBS queue — отдельные scheduling paths.
- Device COV capacity и point-level tuning policy — разные настройки.

### History / Schedule / Calendar / Alarm

- Trend Log objects: type 20 и Trend Log Multiple: type 27; discovery читает Log_DeviceObjectProperty (132) и Description (28).
- History record type inference использует referenced property metadata, then record encoding, then ASN fallback; unknown remains explicit.
- ReadRange by position/time/sequence сохраняет timestamps, status, sequence wrap и typed records.
- Schedule type 17, Calendar type 6. Revision 4+ reads Schedule_Default (174), then Present_Value (85), List_Of_Object_Property_References (54), Description (28); older revision omits Schedule_Default.
- Schedule inference follows Schedule_Default → Present_Value → reference PropertyInfo → Weekly_Schedule (123) → Exception_Schedule (38) → String fallback.
- Weekly schedule is exactly seven days; exception entries preserve source order and priority; Calendar entries preserve Date / DateRange / WeekNDay.
- CalendarReference dependencies must be resolved and committed atomically with the Schedule.
- Alarm EventNotification reception, event state machine, deduplication and BACnet acknowledgement are separate layers. COV notification queue is not the event buffer.

## 4. Branch source map and integration status

| Source | Unique capability | Integration decision |
|---|---|---|
| #271 `work/bacnet-manager-contracts` | RPM, adaptive group sizing, segmented ComplexACK patch, object metadata catalog, ReadRange, point Learn/discovery commands, Schedule worker reads, port contracts | **Selective source stack**. Do not merge 1209-commit branch wholesale. |
| #277 `work/bacnet-niagara-mixed-name-gate-current` | ZIP-derived manager/discovery/COV docs and simulator regression | **Reference source**. Four docs copied into #270; simulator test to port only after worker/API contract alignment. |
| #278 `work/bacnet-server-niagara-export-model` | BACnet Server APDU/RPC, File, ReadRange, COV UDP delivery/store | **Separate server vertical**. Not a client-driver replacement. Fix Windows atomic replace and prove independent peer E2E before port. |
| #282 `work/bacnet-schedule-calendar-import-current` | Schedule CharacterString codec and Windows stack fix | **C codec source**. Port with its stack patch and Linux/Windows tests, not in isolation. |
| #283 `work/bacnet-calendar-learn-current` | Typed Schedule/Calendar import, references, atomic Station transaction, UI manager | **Schedule vertical source**. Depends on #271/#282 code; not yet part of #270. |
| #272–#274 | alternate Schedule validation/wire decoder/Supervisor import chain | **HOLD for overlap review**. #273 wire decoder may contain unique codec logic; do not close yet. |
| #276 | Niagara Schedule reference-value type inference | **HOLD for semantic comparison** against #283. Preserve PropertyInfo precedence if unique. |

## 5. Verified product gaps at #270 before next code port

The inspected #270 BACnet C Worker `main.c` is 804 lines and has no `read_property_multiple`, `read_range`, `discover_schedules`, `enumerate_point_objects` or `poll_batch` command handlers. The #271 worker version is 3,882 lines and contains RPM, ReadRange, point enumeration/discovery, Schedule discovery/details and poll paths. The #270 Rust Engineering API currently exposes generic discovery inbox/accept routes; it does not yet expose the full BACnet point Learn, Schedule import, or History import command flow.

Therefore the manager-column correction above is a semantic contract fix, not a claim that the BACnet client vertical is complete.

## 6. Required integration sequence

1. **Worker protocol foundation:** selectively port #271's RPM plan, adaptive sizing, segmented ComplexACK handling, 4096-byte character string support and object-type metadata into the current #270 C Worker. Preserve the current IPC/READY/heartbeat/Worker Data Plane contract; do not overwrite the whole Worker main blindly.
2. **Point Learn vertical:** wire C commands (object enumeration, property discovery, array elements, priority-array check) through Rust Supervisor, validate worker/runtime generation and device identity, then expose authenticated Learn API and explicit Station acceptance.
3. **COV client lifecycle:** implement confirmed/unconfirmed subscription, notification decode, capacity accounting, cancellation, renewal and polling fallback. Keep this separate from Server COV.
4. **Schedule / Calendar:** port #282 codecs and #283 typed model/import path after dependencies are reconciled; resolve Calendar references and persist Schedule + Calendar atomically.
5. **History:** port ReadRange + Trend Log discovery/import with sequence/time semantics and typed records.
6. **Server/COV:** separately port #278 after Windows durable-store atomic replacement and independent BACnet peer acceptance.
7. For every vertical: Linux + Windows CI on exact HEAD, unit/fuzz/sanitizer tests, independent simulator/peer E2E, restart/replay where durable delivery is involved.

## 7. Release evidence rule

A ZIP class name, manager descriptor, imported document or C unit test alone does not establish a working feature. Readiness is raised only when the complete path is traced:
**Workbench action → authenticated Rust API → Rust Supervisor → leased C Worker → BACnet response → Rust validation → Station transaction/runtime → UI refresh and audit**.

Do not mark an operation executable while any link in this chain is missing.
