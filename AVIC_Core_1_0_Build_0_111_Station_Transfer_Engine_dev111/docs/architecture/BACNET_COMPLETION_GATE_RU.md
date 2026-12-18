# BACnet completion gate — AVIC

Статус: **IN PROGRESS — не объявлять завершённым до прохождения всех acceptance gates**.  
Рабочая ветка: `work/bacnet-manager-contracts`; PR #271.  
Reference: `reference/niagara-materials-archive/niagara/modules/bacnet-rt.jar`, `bacnet-wb.jar`, `bacnet-ux.jar` и связанные Niagara XML/classes.  
Реализация: Rust owns engineering/runtime/control; C owns BACnet protocol I/O; HTML5 presents the canonical Rust tree. No Java runtime and no Python runtime/test/CI dependencies.

## Verified code inventory at the audit point

| Capability | Source evidence | Current status |
|---|---|---|
| BACnet/IP C worker lifecycle, strict IPC, discovery, ReadProperty | `native-workers/bacnet-c-worker/src/main.c` | Implemented code paths; exact-head CI and hardware acceptance must be separately evidenced |
| Device discovery observations and conflict detection | same `main.c`, `do_discover` | Implemented bounded observation path; Rust manager promotion/tree E2E must be proven |
| Object_List enumeration and Niagara Learn behavior | same `main.c`, `do_enumerate_point_objects` | Implemented code path; verify all object/property cases against archive |
| RPM planning and adaptive group fallback | `bacnet_rpm_plan.c`, `main.c`, Rust Host Control | Implemented code path; Host Control now retries the same device-scoped PollList with ReadProperty on Niagara Reject 9; Reject 1 APDU reduction/split retry and persistent per-device capability cache remain open |
| Selected point property discovery, facets, array elements, priority array check | same `main.c` | Implemented code paths; verify complete Niagara class/property semantics |
| Typed application values | `value_codec.c` | Scalar/sequence codec exists; complex constructed BACnet values (including schedules) need dedicated codecs |
| TrendLog ReadRange | same `main.c`; Rust `bacnet_manager_contract.rs` | ReadRange path exists; import, timestamp/status fidelity, paging and Station Historian E2E remain gates |
| BACnet manager descriptors and Niagara operation/property plans | Rust `bacnet_manager_contract.rs` | Contracts and unit tests exist; not proof of complete executable manager workflows |
| BACnet Schedule Import/Export | Rust `bacnet_manager_contract.rs` | Property selection, type probes, detail-read plan and export write plan exist; C protocol schedule decode/read and authorized write workflow are not yet integrated |
| Physical WriteProperty / priority commands | C worker currently returns `WRITE_DISABLED` | Intentionally closed; no physical write until Command Engine, RBAC, LEASE→ARB→VALID, audit, interlocks, timeout ambiguity and physical readback are end-to-end proven |
| BACnet MS/TP | `native-workers/bacnet-mstp-c-worker/src/mstp_*.c` | Frame/FSM/MAC modules and tests exist; executable `main.c` is explicitly not operational pending license/HAL/serial lease/supervisor/data-plane integration |
| Rust Station Runtime telemetry | common Worker Data Plane + BACnet telemetry publisher | Publisher exists; exact end-to-end BACnet worker → authenticated ingress → canonical Point Runtime proof is a required gate |
| HTML5 BACnet managers/tree | Rust manager contracts describe Niagara manager roles | Must prove live manager operations bind to canonical Rust objects; descriptors alone are not a completed UI |

## Completion sequence — do not skip

### A. BACnet/IP device and point manager
- [ ] Exact Niagara reference members identified for Device Manager, Point Manager, discovery jobs, property metadata and inbox promotion.
- [ ] Discovery result provenance, duplicate Device Instance conflicts and address changes are retained.
- [ ] Device candidate preview/accept creates canonical Rust device/network objects with RBAC and audit.
- [ ] Object_List, object identifiers, object names, required properties, facets, array elements and priority-array inspection are parity-tested.
- [ ] Point Learn creates canonical Rust points; no parallel driver-local point store.
- [ ] ReadPropertyMultiple negotiation, segmented/single/grouped request strategy and per-property fallback tested with ACK/Error/Abort/Reject/timeout and malformed/late replies. (Reject 9 immediate ReadProperty retry is implemented in Host Control; persistent per-device disable and Reject 1 adaptive APDU/split remain open.)
- [ ] Poll scheduler is bounded, fair, cancellable and isolated per device; no full Object_List scan on each poll. (Station Runtime timer → bounded PollList outbox and pollNow/DIBS enqueue exist; the production Host dispatcher still needs to drain the outbox, map canonical ProxyExt bindings, and return correlated results.)
- [ ] BACnet Status_Flags (in_alarm, fault, overridden, out_of_service) remain separate protocol facts and are mapped by Rust Point Runtime policy; communication failure is not confused with a device status flag.

### B. BACnet history
- [ ] TrendLog and TrendLogMultiple discovery matches Niagara manager behavior.
- [ ] ReadRange by sequence/time/position has bounded page sizes, no gaps/duplicates, and deterministic continuation.
- [ ] LogRecord timestamp, datum, status flags and error markers decode without loss.
- [ ] Runtime history admission, archive persistence and UI history view are tested end-to-end.

### C. BACnet Schedule Import
- [ ] Discover Schedule and Calendar candidates; apply Niagara protocol-revision property selection.
- [ ] Read Schedule_Default (where supported), Weekly_Schedule indices 1..7, Exception_Schedule count index 0 and entries 1..N.
- [ ] Decode constructed BACnet TimeValue, DailySchedule, SpecialEvent, CalendarEntry and date/date-range/weekday-range forms; reject malformed, unsupported and oversized encodings.
- [ ] Infer schedule value/reference type using Niagara probe order; retain priority, event period, calendar references, time/value pairs and default value.
- [ ] Preview imported schedule before promotion; validate timezone, date ranges, duplicate events, out-of-range times and unsupported values.
- [ ] Promote to canonical Rust Schedule model and Scheduler with provenance and audit; no direct C ownership of schedules.

### D. BACnet Schedule Export and command safety
- [ ] Export planning matches Niagara property and array ordering.
- [ ] WriteProperty encoding for supported schedule/calendar structures is golden-vector tested against the reference semantics and independent BACnet simulator.
- [ ] Write path is implemented only through Rust Command Engine; C worker receives a narrowly scoped, authorized, fenced operation.
- [ ] BACnet priority array, relinquish default, NULL relinquish, priority 1..16, arbitration, write ACK vs physical readback, uncertain outcome and safe retry policy are tested.
- [ ] Audit records actor, object/property, requested value, priority, authorization, protocol result and readback.
- [ ] Until all previous gates pass, physical write remains disabled.

### E. BACnet MS/TP
- [ ] Resolve approved stack/license profile; no GPL/Apache incompatibility is guessed.
- [ ] Implement actual RS-485 HAL and exclusive Rust serial port lease.
- [ ] Connect existing frame parser, MAC and FSM to real RX/TX, token timing, poll-for-master, reply timeout, retry and bus recovery.
- [ ] Integrate Supervisor lifecycle, generation/epoch fencing and common authenticated Data Plane.
- [ ] Linux/Windows supported hardware path and physical RS-485 acceptance pass; unsupported host/adapter combinations fail closed.

### F. Whole-driver acceptance
- [ ] Niagara XML/JAR/classes evidence linked to each behavior row.
- [ ] Rust/C golden vectors, negative/fuzz tests and simulator E2E pass.
- [ ] Exact HEAD Linux and Windows format/build/test/lint CI pass.
- [ ] Runtime restart, stale generation, worker crash, network loss, queue overflow, reconnect and duplicate/out-of-order responses pass.
- [ ] HTML5 tree shows the same canonical Station objects and manager states as Rust; discovery candidates are not silently auto-accepted.
- [ ] No Java/Python runtime, fallback, harness, config, CI or release dependency.
- [ ] Hardware soak/field acceptance recorded separately from simulator results.

## Reporting rule

Do not publish a completion percentage from code presence, manager descriptors or unit tests alone. Report each row as: `implemented`, `unit-tested`, `simulator-tested`, `runtime-integrated`, `hardware-accepted`. Overall BACnet completion is reached only when all required rows have the evidence appropriate to their risk. Read-only BACnet/IP and BACnet MS/TP are separate readiness states; Schedule Export and physical commands must not be described as ready while they remain fail-closed.

### Последний CI-разбор — 2026-12-16

На HEAD `ba77b389695ec1769698457d36e7ad727b62dd7e` Linux/Windows Rust jobs и BACnet/IP integration jobs остановились на ошибке компиляции `E0573` в `transactional_engineering_store.rs:83`: поле `bacnet_proxy: None` ошибочно попало в объявление `PhysicalPointCandidate` как поле-типа. Поле удалено из объявления; реальные `Point` fixtures сохраняют `bacnet_proxy: None`. На том же HEAD нативные BACnet/IP C tests прошли 9/9, BACnet MS/TP foundation прошёл Linux и Windows, Architecture Gate, Rust-only Release Guard, Worker Data Plane SDK и HTML5 Engineering Tree прошли. После исправления требуется новый подтверждённый CI на актуальном HEAD; предыдущие compile failures не считать устранёнными до повторного прогона.

### Обновление 2026-12-18 — Niagara Schedule PropertyInfo lookup

Проверен первоисточник `bacnet-rt.jar → com/tridium/bacnet/objectTypes.xml`: XML header указывает ANSI/ASHRAE 135-2004, Protocol_Version 1, Protocol_Revision 4. В AVIC добавлен статический Rust ASN lookup по 43 стандартным BACnet object types: 1 169 property declarations, 1 168 уникальных пар (object_type, property_id). Источник включает стандартные Niagara свойства; vendor-specific PropertyInfo пока не заявляется.

- `avic-engineering-core/src/bacnet_niagara_property_catalog.rs` содержит таблицу ASN, включая scalar и constructed значения, и тесты полноты количества записей и контрольных значений.
- `bacnet_schedule_reference_property_asn_types` разбирает фактический C Worker envelope: одиночный `device_object_property_reference` или упорядоченный массив typed values. Для каждой записи берутся `value.object_type` и `value.property_id`; неизвестная пара сохраняется как `None` и пропускается по правилам Niagara.
- Host Control передаёт полученные ASN в `infer_bacnet_schedule_value_kind_with_references`. Ссылки не вызывают дополнительных сетевых чтений целевых Present_Value. Порядок ссылок сохранён; после них остаются Weekly_Schedule и Exception_Schedule fallback.
- Добавлены Rust regression tests для отсутствующей первой PropertyInfo, последующей разрешённой ссылки, одиночной ссылки и precedence над Weekly_Schedule.
- Это закрывает lookup стандартного Niagara PropertyInfo в Rust для inference. Полный Schedule Import всё ещё не завершён: Calendar import, преобразование Schedule/Exception/Calendar в canonical Station Schedule model, timezone/date validation, preview/promotion, симуляторный E2E и Schedule Export остаются открытыми.

Изменения находятся в PR #276. Кодовый снимок каталога и Host Control — `9616d1722f691404882a3fd13ec861411625242d`; дополнительный тест порядка нескольких разрешённых ссылок добавлен в `84e66d0973744830c4861e629ca60a2bc1ffd814`. На момент записи соответствующие CI jobs были queued; не считать этот срез прошедшим compile/test/lint до результатов на exact HEAD.

### Обновление 2026-12-18 — Niagara Point Learn и постраничная агрегация

Проверка выполнена по bacnet-rt.jar, bacnet-wb.jar, bacnet-ux.jar из niagara.zip, включая bytecode BBacnetDiscoverJob, BBacnetDiscoverPointsJob, PointLearn.toTypes(), PointLearn.isExisting() и BacnetDiscoveryUtil.

- Rust Learn aggregation строго сравнивает на всех страницах только device capabilities: RPM support, segmentation transmit support, remote/local/negotiated max APDU.
- rpm_initial_group_size, rpm_plan_mode, object_name_strategy, learn_properties_strategy считаются page-local planning metadata. При различиях aggregate получает mixed; переход обратно к стратегии первой страницы не сбрасывает mixed.
- Регрессионный тест покрывает последовательность rpm_single_unsegmented → rpm_apdu_groups → rpm_single_unsegmented, изменение initial group size и отказ при изменении negotiated APDU.
- BACnet simulator E2E применяет то же правило агрегации, а не сравнивает page-local metadata как характеристики устройства. Fixture содержит короткие имена, длинные имена и короткие имена на последующих страницах; длинные Description сохранены для проверки Host response backoff.
- HTML Point Learn применяет Niagara PropertyInfo.facetControl: no → без point facets, units → только units, остальные допустимые значения → все доступные facets. priPV остаётся отдельной manager-функцией и не смешивается с обычными point facets.
- Facet-значения теперь видны на строках свойств Learn. Их полное сохранение в canonical Station Point и Niagara-equivalent engineering-unit mapping остаются отдельной задачей; отображение facet-данных не считается завершённой записью facets в Station Model.

Изменения находятся в PR #271. Кодовый снимок реализации — commit 1856391f4448e0bc1d42231cdf6ad2feec35a103; эта запись — последующий docs-only commit. Обязательный CI должен быть подтверждён на новом exact HEAD; не повышать статус BACnet до simulator PASS.


## Обновление 2026-12-18 — Niagara Calendar Date_List import model

Повторно сверены BBacnetCalendarEntry, BBacnetCalendarEntryFE, BBacnetScheduleImportManager$Learn и BACnet Worker codec (value_codec.c, do_read_calendar_details).

- Niagara Calendar Learn использует BACnet Calendar object type 6; Discover читает только Description (28), а содержимое раскрывается отдельно через Date_List (23): сначала array index 0 для количества, затем элементы 1..N.
- В Niagara BBacnetCalendarEntry ровно три choice: Date (tag 0), DateRange (tag 1), WeekNDay (tag 2). C Worker уже декодирует их в typed envelope calendar_entry с формами date, date_range, week_n_day; Rust теперь валидирует этот реальный codec shape, не принимает неизвестные choice и сохраняет BACnet wildcard/pattern значения.
- Добавлен BacnetCalendarImportAccumulator: он принимает только последовательные страницы, сверяет device/object identity, entry_count, array index, next offset и completion; любая read_error или пропущенная/неверная запись запрещает завершить импорт. Ограничения совпадают с bounded Worker API: до 512 записей, страницы до 16.
- Host Control проверяет успешные Date_List записи через нативный BacnetCalendarEntry parser, а не только по признаку JSON object.
- Сверено SlotPath.escape в baja.jar (EscUtil$SlotEsc): после Niagara замены / на . используется $-hex escaping, а не backslash escaping; helper и регрессия приведены к этому поведению.
- Добавлены тесты всех трёх choice, wildcard, malformed values, page continuity, partial import refusal, identity matching и SlotPath name escaping.

Граница готовности: Calendar discovery и paged detail transport уже существуют в C Worker/Host Control; этот блок добавляет Rust domain parsing/validation/accumulation. Полное сохранение импортированного Schedule/Calendar в канонический Station документ, транзакционная promotion, UI Learn selection и simulator end-to-end остаются следующей частью Schedule Import и не объявляются завершёнными.


## Обновление 2026-12-18 — Niagara Schedule/Calendar canonical Station import

Повторно сверены BACnet C Worker codec (value_codec.c), Host Control schedule_details_result / calendar_details_result, Niagara BBacnetCalendarEntry, BBacnetCalendarEntryFE и BBacnetScheduleImportManager$Learn.

- Исправлено различие двух ASN-моделей: Weekly_Schedule — typed value weekly_schedule с семью дневными массивами; Exception_Schedule — постраничный special_event, внутри которого периодом может быть CalendarEntry (Date/DateRange/WeekNDay) либо Calendar object reference. Date_List остаётся отдельным calendar_entry с тремя Niagara choice. Host Control теперь валидирует каждый ответ соответствующим типизированным парсером; SpecialEvent больше не ошибочно передаётся в CalendarEntry parser.
- Добавлены нативные Rust-модели времени Schedule (hour/minute/second/hundredths), значений (Null/Boolean/Unsigned/Signed/Real/Double/Enumerated), семи дней Weekly_Schedule, SpecialEvent, CalendarEntry и CalendarReference. Проверяются границы времени, порядок значений в течение дня, priority 1..16, тип объекта Calendar reference и совместимость значения с Boolean/Numeric/Enumerated/String Schedule.
- Добавлен BacnetScheduleDetailsAccumulator: он требует успешный Weekly_Schedule, проверяет повторяемую недельную структуру между страницами, непрерывные Exception_Schedule offsets, count, array indexes и полное чтение всех SpecialEvent. Ошибка чтения или незавершённая страница не может стать импортируемым Schedule.
- Каноническая Station расширена конфигурационными schedules и calendars (с backward-compatible serde defaults). Сущности включены в проверку ID, ссылок на настроенный BACnet Device, лимит размера модели, ревизии и документный codec. Schedule сохраняет недельный шаблон, исключения и BACnet binding; Calendar — Date_List и BACnet binding.
- Добавлены promote_schedule_import_batch, promote_schedule_into_station и promote_calendar_into_station. Batch позволяет атомарно добавить Schedule вместе с Calendar, на который ссылается его SpecialEvent, одной новой ревизией Station и документа. Проверяются device scope, object identity, дубликаты, CAS по document/station revision и полная повторная валидация документа перед передачей его в DurableProjectStore.
- Добавлены тесты всех трёх CalendarEntry choice, Weekly_Schedule, SpecialEvent, Schedule paging, неполных/ошибочных страниц, несовместимых value kinds, повторного импорта, stale revision, CalendarReference и атомарного Schedule+Calendar promotion.

Оставшиеся границы: этот блок формирует и валидирует новую каноническую StationDomainDocument, которую затем нужно сохранить через DurableProjectStore::save_station_domain в авторизованной команде. UI Learn selection/preview и вызов promotion через Engineering API ещё не подключены. Worker codec не поддерживает все возможные BACnet Schedule primitive tags (например, CharacterString); такие значения остаются fail-closed, а vendor-specific PropertyInfo не входят в стандартный Niagara objectTypes.xml catalog. Simulator end-to-end Schedule/Calendar import/export ещё не выполнен.


Дополнительная интеграция в Engineering Store:
- TransactionalEngineeringStore получил BacnetScheduleImportPromotionBatch и promote_bacnet_schedule_import. Метод проверяет текущий generation token, Project/Application/Station scope и ожидаемые document/station revisions, строит Schedule+Calendar batch, затем публикует весь EngineeringConfigurationSnapshot одной новой транзакционной generation через существующий manifest CAS.
- Добавлен интеграционный тест, который создаёт BACnet Device с каноническим адресом вида host:port/device-instance/N, атомарно добавляет Calendar и Schedule с CalendarReference, перечитывает сохранённый snapshot и проверяет отказ на устаревшем generation.
- Station Model и import resolver распознают оба уже используемых адресных представления BACnet Device: device:N и host:port/device-instance/N. Schedule/Calendar identity проверяется по настроенному BACnet Device, а не по произвольной строке имени.
- Schedule/Calendar IDs теперь проходят общую проверку уникальности инженерных сущностей; их количество и вложенные Weekly_Schedule/Exception_Schedule/Date_List записи входят в общий лимит Station model.

Граница: метод TransactionalEngineeringStore готов как persistence boundary, но авторизованный HTTP import command, повторная серверная проверка выбранных Learn rows через Supervisor и UI selection/preview ещё не подключены. Нельзя считать весь Schedule Manager завершённым до этого шага и simulator E2E.

## Niagara ZIP: Schedule / Calendar Learn и Station Import

Источник семантики — классы из `niagara.zip`, а не предположения по BACnet:
- `com.tridium.bacnet.job.BBacnetDiscoverSchedulesJob`;
- `com.tridium.bacnet.ui.schedule.BBacnetScheduleImportManager$Learn`;
- `com.tridium.bacnet.ui.schedule.ScheduleLearn`;
- `com.tridium.bacnet.schedule.BBacnetCalendarEntry` и `BBacnetCalendarEntryFE`;
- `com.tridium.bacnet.schedule.BBacnetScheduleImportExt`.

Niagara Learn Table использует колонки Name, ObjectId, ScheduleType, DataType, Description. `isExisting()` сравнивает BACnet Object ID через Schedule Import Extension; `isMatchable()` проверяет тип целевого компонента; `toTypes()` возвращает Calendar для Calendar-объекта, четыре Schedule-типа при пустом DataType и один тип при установленном DataType. Импортированная строка получает Object ID binding. Это поведение AVIC реализует нативными Rust-моделями, без переноса Java-кода.

Discover соответствует типам BACnet Schedule (17) и Calendar (6). Для Calendar читается Description. Для Schedule Niagara читает Schedule_Default (174) при Protocol Revision >= 4, Present_Value (85), List_Of_Object_Property_References (54) и Description (28); для старых ревизий Schedule_Default не запрашивается. Вывод типа следует приоритету Schedule_Default → Present_Value → PropertyInfo по ссылкам → Weekly_Schedule → Exception_Schedule → String fallback. Для ссылок используется первый распознанный PropertyInfo в исходном порядке; целевые Present_Value не читаются для угадывания типа.

Calendar Entry хранит choice Date, DateRange или WeekNDay; Special Event может ссылаться на Calendar Object. При импорте AVIC повторно выполняет Discover через Supervisor, перечитывает все страницы Weekly_Schedule, Exception_Schedule и Date_List, проверяет binding, offsets, завершённость страниц и Calendar Reference, затем сохраняет Schedule и необходимые Calendar одной CAS-транзакцией Engineering Store.

HTTP команда `POST /api/v1/projects/{project}/applications/{application}/stations/{station}/drivers/{driver}/schedules/import` принимает только transaction_id, device_instance и выбранные Object ID/type. Имена, описания и BACnet typed values браузеру не доверяются: они берутся из повторного чтения Worker. Runtime worker_id/generation должны оставаться неизменными на протяжении операции. Revision fences берутся из серверного снимка и повторно проверяются при commit.

Импортированные ресурсы проецируются в Engineering Tree как Station → Schedules → Schedule и Station → Calendars → Calendar. Узлы несут BACnet Device Instance, Object Type/Instance, Schedule Type, Data Type и Description. Learn UI позволяет выбирать строки и тип целевого Schedule; после импорта перечитывает каноническое Station-дерево.

### Ограничение primitive codec

Niagara может предложить String Schedule для строковых и иных неподдерживаемых PropertyInfo ASN-типов. Но закреплённый upstream BACnet Stack `45f9831` в `BACNET_PRIMITIVE_DATA_VALUE` поддерживает только Null, Boolean, Unsigned, Signed, Real, Double и Enumerated; CharacterString, Date, Time и ObjectIdentifier в Schedule TimeValue не представлены. Поэтому AVIC не разрешает импорт этих типов через UI/API до отдельного bounded decoder/encoder extension в C Worker и тестов round-trip/fuzz. Нельзя добавлять несуществующее поле в union или молча подменять тип.

Проверки на текущих ревизиях включают Station Tree Schedule/Calendar projection, атомарное сохранение, API Linux/Windows, HTML syntax/browser regression, BACnet C Worker Linux/Windows и ASan/UBSan fuzz. Статус полного Schedule Manager остаётся открытым до simulator E2E и полного CI на одной точной ревизии.
