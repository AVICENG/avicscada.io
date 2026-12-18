# BACnet Niagara Schedule и TrendLog: bytecode сверка

Статус: классы из `bacnet-rt.jar` декомпилированы через `javap -p -c`; Rust contracts добавлены. Текущий HEAD пока не имеет подтверждённых CI runs.

## Schedule discovery

Проверенные классы:
- `BBacnetDiscoverSchedulesJob`
- `BBacnetScheduleImportExt`
- `BBacnetScheduleExport`
- `ScheduleSupport0`
- `ScheduleSupport4`

### Discovery scope и свойства

- Discovery принимает только BACnet object types 17 (Schedule) и 6 (Calendar).
- Calendar запрашивает только Description (28).
- Schedule до protocol revision 4 запрашивает Present_Value (85), List_Of_Object_Property_References (54), Description (28).
- Schedule revision 4+ запрашивает Schedule_Default (174), Present_Value (85), List_Of_Object_Property_References (54), Description (28).
- Для discovery row сохраняются object name, object identifier, Schedule data type, schedule type и Description.

### Schedule type inference

- Calendar напрямую классифицируется как Calendar Schedule.
- Для Schedule сначала анализируется Schedule_Default (174), если revision >= 4.
- Затем Present_Value (85).
- Затем List_Of_Object_Property_References (54): ссылки обходятся до первой ссылки, по которой удаётся определить тип.
- Если эти источники не определили тип, Niagara читает Weekly_Schedule (123) по индексам 1..7 и пытается разобрать расписание через ScheduleSupport0.
- Для ASN decoded values Niagara разворачивает BBacnetAny; null даёт отсутствие типа; BBacnetListOf перебирает DeviceObjectPropertyReference.
- ASN mapping: Boolean (1) → Boolean Schedule; Real/Double (4/5) → Numeric Schedule; Unsigned/Integer/Enumerated (2/3/9) → Enum Schedule; прочие поддержанные значения → String Schedule.
- Если определить тип не удалось, Niagara сообщает об ошибке и по умолчанию создаёт String Schedule.

### Schedule import/export boundary

`BBacnetScheduleImportExt` наследует стандартный Niagara Schedule Import extension и добавляет BACnet object ID и priority-for-writing. `BBacnetScheduleExport` имеет отдельные действия Read From Device, Read Change Type Parameters и Change Type, а также поля skipWrites, writeEnumAs и outOfService.

Проверенный порядок записи Schedule (из `BBacnetScheduleDeviceExt.sendSchedule`):
1. Schedule_Default (174), только protocol revision >= 4 и если не skipped.
2. Weekly_Schedule (123): сначала попытка bulk array; если не разрешена/не удалась — индексы 1..7.
3. Exception_Schedule (38): сначала bulk array; если не разрешена/не удалась — индекс 0 (count), затем 1..N.
4. Effective_Period (32), если не skipped.
5. Priority_For_Writing (88), если не skipped.

Для Calendar выполняется только Date_List (23). Bulk и indexed записи кодируются разными ScheduleSupport encoder paths. При ошибках bulk Niagara может перейти к indexed writes; при per-element error поведение зависит от skipWriteOnError и skipWrites. Перед отправкой schedule проверяются ссылки на Calendar objects. Rust contract `schedule_export_complete_write_plan` теперь моделирует полный порядок и skip/bulk варианты; dynamic retry/error policy остаётся на execution layer.

Физические записи AVIC не должны включаться только на основании этих UI полей: они требуют Rust Command Engine authority, LEASE/ARB/VALID, audit и readback.

## TrendLog discovery

Проверенный класс: `BBacnetDiscoverTrendLogsJob`.

- Discovery scope: TrendLog object type 20 и TrendLogMultiple object type 27.
- Discovery property list: Log_DeviceObject_Property (132) и Description (28).
- Если reference (132) указывает на конкретный объект и Present_Value (85), Niagara сначала использует object-type heuristic:
  - object types 0, 1, 2 → Numeric;
  - object types 3, 4, 5 → Boolean;
  - object types 13, 14, 19 → Enum.
- Wildcard object instance 4194303 не считается конкретной ссылкой.
- Если heuristic не сработал, Niagara пробует определить тип по фактическим log records через `BacnetTrendLogUtil.findHistoryTypeByRecords`.
- Последний fallback — ASN type referenced PropertyInfo; unknown/missing metadata приводит к String.
- ASN category mapping: 1 Boolean; 2/3/9 Enum; 4/5 Numeric; 6..8 и 10..12 String; 0 — нет определённого типа.

## TrendLog History Import

Проверенные классы:
- `BBacnetHistoryImport`
- `BAbstractBacnetHistory`
- `BacnetTrendLogUtil`

### Initial ReadRange selection

- ReadRange property: Log_Buffer (131); array index = -1 (whole property).
- По умолчанию max records per request = 10, если configured value = 0.
- Если пользователь включил alwaysRequestByReferenceTime, Niagara использует внутренний range type 7.
- Для protocol revision ниже 3 Niagara использует внутренний range type 4.
- Для revision 3+ по умолчанию используется range type 6 (sequence number).
- Если sequence request получает RejectException reason 6 (unrecognized service), Niagara включает alwaysRequestByReferenceTime и повторяет запрос с range type 7.
- Null response, повторившийся ответ, отсутствие item data или пустой buffer завершает текущий импорт.

### Circular sequence selection

`BAbstractBacnetHistory.determineNextIndex()` читает:
- Total_Record_Count (145);
- Record_Count (141).

Если Record_Count равен нулю или last processed sequence совпадает с Total_Record_Count, новых записей нет. Иначе Niagara начинает с lastSequence + 1, учитывая wrap на `BacnetTrendLogUtil.MAX_SEQ_NUM = 4294967295` и oldest sequence в кольцевом буфере. `incrementSequenceNumber` всегда пропускает sequence 0 и возвращает 1 после максимума.

### Page progression and archive

- После ReadRange Niagara разбирает BACnet LogRecord entries.
- Если FirstSequenceNumber не задан (-1), начальная последовательность выводится из last processed sequence.
- LastSequenceNumberProcessed обновляется на first sequence + количество возвращённых записей - 1.
- Каждый LogRecord преобразуется в Niagara history record, корректируется timestamp по timezone history device extension и append-ится в HistorySpace.
- Ошибка преобразования/append отдельной записи логируется как Ignore trend record; общая ошибка ReadRange превращается в ArchiveException.
- Следующая страница запрашивается, если MoreItems=true или IncludesLastItem=false; следующий sequence вычисляется через Niagara sequence increment.

## AVIC native contracts added

В `avic-engineering-core/src/bacnet_manager_contract.rs` добавлены:
- TrendLog category resolution с Niagara object-type heuristic и fallback order;
- circular buffer next-sequence calculation на основе Total_Record_Count / Record_Count;
- ReadRange initial plan (range types 4/6/7, default batch size 10);
- fallback только для RejectException reason 6 из sequence mode в reference-time mode.

Это Rust contracts, а не утверждение о полной end-to-end интеграции. C Worker текущей ветки реализует ReadRange-by-sequence; reference-time fallback и protocol revision <3 range mode ещё нужно провести через C IPC/API и simulator. Schedule Import C decoding/promotion также остаётся отдельным gap.

## Обязательная валидация

- `cargo fmt --check`, `cargo test`, clippy;
- Linux и Windows CI;
- simulator tests для Schedule revision 3/4, Calendar, Schedule_Default, Present_Value, List_Of_Object_Property_References, Weekly_Schedule fallback;
- TrendLog/TrendLogMultiple sequence, circular wrap, RejectException 6 → reference-time fallback, timezone correction и mixed LogRecord types;
- hardware acceptance на реальном BACnet устройстве.

До прохождения этих проверок статус Niagara BACnet parity остаётся неполным.


## ScheduleSupport0 / ScheduleSupport4: дневные переходы и ASN-кодирование

Дополнительно проверены bytecode `ScheduleSupport0`, `ScheduleSupport4`, вложенные `TimeValue` и компараторы.

- `TimeValue` хранит hour/minute/second/millisecond; сравнение выполняется только по миллисекундам от начала суток.
- Поэтому TreeSet устраняет повторные переходы с одинаковым временем, сохраняя первый добавленный элемент для этого времени.
- Для каждого дневного интервала Niagara добавляет значение на Start.
- Если первый интервал начинается позже 00:00, добавляется переход в 00:00 со Schedule Default.
- Между неприкасающимися интервалами Niagara добавляет default на Finish предыдущего интервала.
- На Finish последнего интервала добавляется default, если Finish не равен нулю.
- ScheduleSupport0 использует упорядоченные `getTimesInOrder()`; ScheduleSupport4 отдельно сортирует TimeValue по времени и затем строит дневное расписание. AVIC normalizer теперь сортирует интервалы, формирует те же start/default transitions и устраняет дубликаты времени по правилу «первый переход побеждает».
- Для Weekly Schedule значения кодируются в контекстном BACnet ASN tag 0; Special Event daily values — в tag 2; priority Special Event — в tag 3. Внутри `encodeTimeValues` каждый TimeValue записывает BACnet Time и значение в зависимости от типа Schedule: Boolean, Numeric, Enum или String. Конкретное приложение-значение выбирается из Schedule type (Boolean/Unsigned/Signed/Real/Double/OctetString/CharacterString/Enumerated), а не угадывается из JSON.
- `Schedule_Default` encoder имеет отдельные ветви Boolean, Numeric, Enum и String; неизвестный тип приводит к IllegalArgumentException.

Rust `normalize_niagara_daily_schedule` и тесты добавлены для gaps, начала дня, окончания дня, сортировки, duplicate time и invalid/overlapping intervals. Это модель семантики расписания, не готовый ASN encoder: следующий шаг — C codec golden vectors для каждого Schedule type и для Weekly/SpecialEvent/Calendar.


## Native C Schedule planner

В BACnet C worker добавлен отдельный C11 модуль:
- `src/bacnet_schedule_plan.h`
- `src/bacnet_schedule_plan.c`
- `tests/test_bacnet_schedule_plan.c`

Модуль реализует ту же нормализацию дневных переходов, что Rust contract, с typed values (Boolean/Numeric/Enum/String), stable sort по времени, default transitions, проверкой пересечений и ограничением 512 интервалов. CMake подключает модуль к worker target и добавляет отдельный CTest target `bacnet-schedule-plan`.

Важно: planner пока не является ASN.1 Schedule encoder и ещё не вызывается из команды физического Schedule write. До появления полноценного encoder и command-authority path нельзя считать Schedule Export реализованным end-to-end.


## ReadRange C callback correctness

Проверка текущего C worker выявила отдельный дефект: handlers ReadRange были зарегистрированы, но `error_handler`, `abort_handler` и `reject_handler` не связывали ответы с активной history transaction. В результате RejectException 6 не доходил до результата `history_read_error`, и worker мог завершать запрос только по TSM timeout. Добавлена проверка `history_target + history_invoke_id + history_state == 0`, после чего сохраняются error class/code, abort reason или reject reason и завершается history state соответствующим кодом. Это обеспечивает передачу RejectException 6 в Rust, но автоматический повтор ReadRange по времени ещё не реализован.
