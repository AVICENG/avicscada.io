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

Отдельно должны быть доказаны: Client и Server interoperability, COV durable idempotent settlement, Read/Write priority arbitration, History/ReadRange, Schedule/Calendar, Atomic File, discovery/Learn, restart/recovery, security/fencing и Niagara ZIP global parity.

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
