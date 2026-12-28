# BACnet — аудит сведения в одну каноническую линию

Дата проверки: 2026-12-21  
Единственная рабочая ветка: `work/bacnet-single-line-2026-12-20`  
Единственный интеграционный PR: #285  
Правило: Niagara 4.7 ZIP задаёт семантику; реализация остаётся AVIC-native Rust + BACnet C Worker. Не переносить старые реализации поверх более новых только из-за истории PR.

## Результат аудита исходных PR

| Источник | Роль | Решение для единой линии |
|---|---|---|
| #271 | Client, Device/Point Manager, Learn, ReadRange, Station contracts | Базовая точка PR #285: head #271 = base SHA PR #285. |
| #277 | Niagara page-local Learn strategy и ZIP-derived manager contracts | Проверять/переносить только отсутствующие тесты и документы. Не создавать второй Learn pipeline. |
| #278 | Server export, APDU, COV subscription/delivery, File services | Серверные COV/File модули в линии #285 уже присутствуют; большинство ключевых файлов совпадает по blob SHA с источником. Отличающиеся Worker/codec файлы не заменять целиком. |
| #282 | Schedule CharacterString codec, CalendarEntry decode, Windows stack safety | Schedule CharacterString CMake patch и test target уже присутствуют в #285. CalendarEntry decoder должен оставаться частью общего C Worker codec; проверять по текущему исходнику и E2E, не переносить старый main.c. |
| #283 | Station-owned Calendar, Schedule↔CalendarReference atomic import, Date_List paging, HTML manager | Calendar model, Schedule import module, API handlers, tree helper и UI tests присутствуют в #285. Отличающиеся файлы API/Core/Store/Host/Tree содержат более поздние изменения; не перезаписывать файлами из расходящейся ветки. |
| #270 | Rust Station Navigator / HTML5 tree, manager catalog and protocol UI | Не сливать целиком: ветка содержит также KNX/SNMP/Modbus изменения и значительно разошлась. Сверять BACnet-specific tree/manager deltas отдельно; брать только отсутствующие BACnet функции и тесты. |

## Проверенные факты в PR #285

- PR #285 основан на head PR #271 (`b81d03349599766d7dc5425691dac70cb611f7c8`).
- В C Worker CMakeLists присутствуют `ApplyBacnetScheduleStringValuePatch.cmake` и target `bacnet-schedule-string-value`.
- C Worker value codec уже кодирует BACnet CharacterString как Schedule primitive.
- Rust Engineering API уже содержит Schedule/Calendar import accumulators и endpoints; tests проверяют атомарное сохранение Schedule + Calendar и отдельный Calendar import.
- Engineering Core содержит `bacnet_schedule_import`, Calendar model и property catalog.
- HTML tree содержит `bacnet-schedule-calendar.js` и его tests.
- Server COV APDU/transport/worker, File APDU/RPC/service и ReadRange реализации присутствуют в канонической ветке.
- Single WriteProperty server ingress now uses the existing `bacnet_server_file_service.c` handler, a bounded APDU replay cache fenced by Station generation/Worker epoch, a nonblocking Station Owner continuation, and the Host Owner point-command pipeline. Downstream ACK plus independent readback and durable Station projection/write-audit commit are required before SimpleACK. This is code-path evidence only; live peer acceptance and CI remain pending.
- WritePropertyMultiple remains registered at the C ingress but is deliberately aborted by the Rust dispatcher before side effects until atomic multi-point Host admission, execution, readback and all-or-nothing audit are implemented.

Эти совпадения доказывают наличие кода в целевой ветке, но не заменяют проверки поведения и независимый BACnet peer acceptance.

## Запреты на миграцию

1. Не делать merge целых #270/#278/#283 в #285: их commit histories diverged; #270 дополнительно содержит чужие протоколы и менеджеры.
2. Не заменять `main.c`, `value_codec.c`, Rust API/Core/Store/Host или `tree.js` файлами из старых веток без трёхстороннего semantic diff.
3. Не добавлять второй BACnet Client, Server, COV queue/journal, Schedule/Calendar import pipeline или альтернативный Manager.
4. Не закрывать исходные PR и не удалять ветки до подтверждения, что все уникальные BACnet-only изменения и тесты учтены в #285.
5. Никакого Python runtime, tooling, tests или CI.

## Оставшиеся шаги сведения

1. Для #277 сравнить Learn page-local tests/ZIP evidence с целевыми tests; перенести только недостающие assertions/docs.
2. Для #270 составить BACnet-only список изменённых файлов; отделить Navigator/UI функции от KNX/SNMP/Modbus и старых реализаций. Перенести отсутствующие UI actions в существующий HTML5 tree.
3. Для #278 подтвердить полный Server service surface и сохранить актуальные target версии Worker/RPC/codec.
4. Для #282/#283 провести exact-head Windows/Linux tests Schedule CharacterString, CalendarEntry Date_List, CalendarReference, restart persistence и atomic promotion.
5. После каждого пакета — exact-HEAD Linux + Windows fmt/test/clippy, C Worker CI, HTML5 tests, Architecture Gate.
6. Оставить #285 единственным PR для BACnet. Закрывать исходные PR можно только после проверки уникальных BACnet-only изменений и сохранения ссылки на них в этом аудите.

## Критерий закрытия

Одна линия: HTML5 Engineering Tree → Rust Engineering Model/Managers → Rust Station Runtime/Supervisor → один BACnet C Worker → BACnet/IP или MS/TP → удалённый контроллер → подтверждённый readback/telemetry/history обратно в тот же Station и Tree.

Отдельно должны быть доказаны: Client и Server interoperability (включая single WriteProperty через независимый BACnet peer), WPM atomic multi-point transaction до её включения, COV durable idempotent settlement, Read/Write priority arbitration, History/ReadRange, Schedule/Calendar, Atomic File, discovery/Learn, restart/recovery, security/fencing и Niagara ZIP global parity.

До выполнения этих критериев BACnet остаётся в работе; наличие всех модулей в одной ветке не означает продуктовую готовность.


## Повторная сверка #270 → #285 (2026-12-21)

Сверены исходники BACnet C Worker по точным blob SHA между head #270 (`f50deff77e4827799934778e01e6609494cf7578`) и канонической веткой #285:

| Файл | Результат | Решение |
|---|---|---|
| `src/bacnet_rpm_plan.c` / `.h` | Blob SHA совпадает | Уже перенесено; повторно не копировать. |
| `src/bacnet_schedule_plan.c` / `.h` | Blob SHA совпадает | Уже перенесено; повторно не копировать. |
| `src/bacnet_object_type_metadata.h` | Blob SHA совпадает | Уже перенесено; повторно не копировать. |
| `src/value_codec.h` | Blob SHA совпадает | Уже перенесено; повторно не копировать. |
| `cmake/ApplyBacnetSegmentedAckPatch.cmake` | Blob SHA совпадает | Уже перенесено; не создавать второй патч. |
| `native-workers/bacnet-c-worker/CMakeLists.txt` | Отличается только тем, что целевая версия дополнительно подключает Schedule CharacterString patch | Сохранить целевую версию #285. |

Итог: отсутствие перечисленных файлов в списке изменённых файлов PR #285 не означает отсутствие их в целевой ветке. Все шесть проверенных компонентов уже присутствуют; копирование из #270 создало бы дубли или откатило бы более новую конфигурацию.

В #270 также есть 51 путь, которого нет в списке файлов PR #285. Это не список недостающих BACnet функций: туда входят общие файлы, KNX/SNMP/Modbus и файлы, унаследованные базовой веткой #271. Каждый кандидат должен быть проверен по содержимому и Niagara BACnet семантике до переноса. Следующий предметный проход — BACnet-only Navigator/HTML5 actions и тесты; generic protocol contracts и чужие драйверы не переносить.


## Повторная сверка Niagara Navigator / HTML5 (#270 → #285)

Сопоставлен `web/engineering-tree/tree.js` по содержимому:

- #270: blob `6e7383ed917492c6c0ab35fb6d025e72272a6aa1`, около 36 KB; содержит общий discovery flow, но только несколько BACnet-специфичных упоминаний.
- #285: blob `a8730d39d4c9700b04d95faeff5ef42f3fafbbb5`, около 138 KB; содержит BACnet Device Manager / Point Manager, Discover, Learn, facets, ARRAY→ELEMENT, Priority_Array, пакетный импорт в Station, Schedule/Calendar и WriteProperty с ACK + удалённым readback.

Решение: старый `tree.js` из #270 не переносить. Это не пропущенная часть, а более ранняя и существенно менее полная версия. Каноническая UI-реализация остаётся в #285; дальше проверять её по Niagara manager lifecycle и acceptance tests, не создавать второй Navigator или второй Learn flow.

## CI после аудиторского коммита

Для коммита `f86f0d540bf6c4d8c603d571f2000b5e4e579d35` созданы exact-commit PR workflows. На момент проверки: Architecture Gate — PASS; Rust-only Release Guard — PASS; HTML5 Engineering Tree, BACnet/IP C Worker, Rust Supervisor, Worker Data Plane и Modbus/KNX jobs — ещё выполняются. Это статус на момент проверки, не итоговый PASS.


### Проверка C Worker test targets из #270

Четыре файла, которые отсутствовали в списке изменённых файлов #285, проверены по blob SHA и оказались идентичными между #270 и целевой веткой:

- `tests/test_bacnet_rpm_plan.c` — `cdb367ee8721f5d1b568562c1a246dfbba3de8bd`;
- `tests/test_bacnet_schedule_plan.c` — `03b0ab87dcc000b61a9e3fdf146b80f91ff4ab75`;
- `tests/test_bacnet_segmented_ack.c` — `7fdd98a8d5e9cb4e8fed2168edb6feecdeff1ae8`;
- `tests/test_object_type_metadata.c` — `a96c5f1a9b9ffbe17749b7939612957eff8a99f2`.

Целевой CMakeLists включает соответствующие test targets, RPM/Schedule plan sources и RPM fuzzer. Значит, эти тесты и реализации уже подключены в #285; перенос не требуется. Это проверка подключения в сборку, а не утверждение, что тесты прошли на текущем HEAD.


## Проверка уникальных BACnet manager contracts из #270

Дополнительно раскрыты исходники `niagara_point_manager_contract.rs`, `niagara_manager_contract.rs`, `bacnet_manager_contract.rs` и `station_tree_api.rs`.

1. `niagara_point_manager_contract.rs` из #270 — смешанный BACnet + Modbus контракт. Его BACnet-часть (ASN tag mapping, PointLearn.toTypes ordering, binary Present_Value special case, array index > 0, полный ключ ObjectType/ObjectInstance/Property/ArrayIndex) уже реализована внутри канонического `bacnet_manager_contract.rs` в #285. Там же уже присутствуют Learn row defaults, identity match, default naming, facets и Point Manager columns. Поэтому переносить модуль целиком нельзя: это создаст второй контракт и вернёт Modbus semantics в BACnet-specific слой.
2. `niagara_manager_contract.rs` из #270 — общий каталог manager facets/operations для нескольких протоколов. Каноническая ветка уже имеет более специализированный `bacnet_manager_contract.rs`, а Station Tree строит BACnet manager nodes через BACnet descriptors. Общий модуль не переносить в BACnet ветку.
3. `bacnet_manager_contract.rs` #285 новее исходника #270 (201004 против 190078 символов); в #270 обнаружен старый одиночный `FILE_OWNER = BacnetFileFolder`, тогда как целевой контракт уже использует `FILE_OWNERS = [BacnetExportTable, BacnetExportFolder]` и расширенный Schedule export lifecycle. Сохранить целевую версию; не откатывать старую семантику.
4. `station_tree_api.rs` #270 содержит отдельный тест `bacnet_devices_are_projected_under_protocol_network_and_device_folder`; его ключевые проверки уже присутствуют в #285 под новым тестом: BACnetNetwork component type, Device Manager node, Devices folder, BacnetPointDeviceExt, Point Manager и Niagara manager extensions. Перенос теста целиком не нужен.
5. Единственный BACnet-named Rust файл из #270, которого нет в целевой ветке, — `bacnet_point_binding_contract.rs`. Он определяет отдельную модель `BacnetPointBinding` поверх `PointOwner::Physical::source_binding`. Это ранее выявленный дубликат: канонический Station Point уже использует `BacnetProxyExt` и его версионированное binding-представление. Файл намеренно не переносить и не подключать.
6. `bacnet_port_contract.rs` и BACnet C fuzz/plan test files проверены по blob SHA: уже идентичны в #270 и #285.

Итог этого прохода: новых BACnet реализаций для копирования из #270 не найдено. Все обнаруженные различия либо уже реализованы в более полном целевом контракте, либо являются дублирующей моделью/смешанным общепротокольным кодом. Сведение означает сохранить каноническую реализацию и зафиксировать исключённые дубли, а не механически увеличивать diff.


## Сверка оставшихся интеграционных PR

- #277: все изменённые пути уже входят в список изменённых файлов #285; отдельного файла для переноса не осталось.
- #278: все 82 изменённых пути #278 входят в список изменённых файлов #285; COV/File server work не переносить повторно.
- #282: единственный путь, отсутствующий в списке изменённых файлов #285, — `src/value_codec.h`; его blob SHA `9a5583ecb842d17220c70a10239d093c614d82d8` совпадает с #285. Изменение уже унаследовано/присутствует, перенос не нужен.
- #283: все изменённые пути входят в список изменённых файлов #285.

## Последний полностью завершённый CI-срез

На коммите `5673a635b4952a050ed158707e2e2bc75ec3ea60` все относящиеся к BACnet/единой линии workflows завершились успешно:

- BACnet/IP C Worker: Windows, Ubuntu и libFuzzer + ASan + UBSan — PASS.
- Rust Supervisor: Engineering API/Core/Host, Station Runtime и Security Core на Linux/Windows — PASS.
- HTML5 Engineering Tree — PASS.
- Architecture Gate — PASS.
- Rust-only Release Guard — PASS.

Это exact-commit CI evidence для `5673a63`, не для более позднего HEAD. На следующем commit `6962827` Architecture Gate и Rust-only Release Guard уже PASS, а HTML5, BACnet/IP и Rust Supervisor jobs ещё выполняются.
