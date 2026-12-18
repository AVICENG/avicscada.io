# BACnet: verified Niagara Point Discovery behavior

Статус: поведение сверено с bytecode классов из `bacnet-rt.jar`; реализация AVIC в Rust-контракте начата, но ещё не подтверждена запуском cargo test и C-worker E2E.

## Проверенные классы

- `com.tridium.bacnet.job.BBacnetDiscoverPointsJob`
- `com.tridium.bacnet.job.BBacnetDiscoverJob`
- `com.tridium.bacnet.job.BacnetDiscoveryUtil`

Методы проверены через `javap -p -c`, включая `discoverProperties`, `buildPropertyChildren`, `discoverElements`, `doDiscoverFacets`, `checkForPriorityArray`, `discoverFacets`, `getFacetProps` и статическую инициализацию facet map.

## Initial Point Learn: exact Niagara job sequence

Дополнительно проверены bytecode методов BBacnetDiscoverJob.run(), readObjectList(), readObjectVals() и readObjectValsRP() из bacnet-rt.jar, а также BBacnetDiscoverPointsJob.addDiscoveryChild() и Workbench PointLearn.

Niagara initial Learn выполняет фазы именно в таком порядке:

1. Читает Device.Object_List. Если чтение самого Object_List не удалось, job завершается ошибкой; пустой/неподдерживаемый список не маскируется как успешно найденные точки.
2. Перебирает Object Identifier в исходном порядке и создаёт внутренние IdVals только для объектов, прошедших doForId().
3. Фаза Object_Name: запрашивает property 77 для каждого объекта. В Niagara progress/log для этого диапазона выделен участок 15–40%.
4. Для каждого объекта очищает промежуточный набор и назначает ровно discovery property IDs из getDiscoveryPropIds(). В текущем bytecode это primary value property + Description (28); Object_Name (77) уже получен отдельной фазой.
5. Фаза discovery properties занимает участок 45–70%. Результаты привязываются к исходному Object Identifier и ожидаемому Property ID; Niagara явно бросает IllegalStateException при несовпадении Object ID или Property ID в RPM result.
6. addDiscoveryChild() создаёт корневую BDiscoveryPoint из имени, Object Identifier, primary property/value и Description. Ошибка чтения свойства сохраняется как диагностическое значение; отсутствующий primary PropVal не создаёт корневую строку.
7. Workbench PointLearn.jobComplete() получает корневые BDiscoveryPoint и обновляет таблицу. Раскрытие строки вызывает BBacnetDiscoverPointsJob.discover() отдельно; это не предварительная загрузка полного дерева.

### Niagara RPM sizing для initial Learn

- Если удалённое устройство сообщает segmented-transmit capability, Niagara сначала пытается выполнить один RPM на весь текущий набор.
- Если единичный RPM не удался, Niagara переходит к группам. Начальный размер группы рассчитывается от меньшего из local/remote Max APDU (базовый делитель 50).
- После успешного ответа размер следующей группы уточняется по максимальному и среднему размеру полученных property values; в bytecode используется запас 3× среднего размера и максимальный размер одного значения.
- При исключении на группе Niagara возвращается к началу этой группы и уменьшает размер вдвое. После исчерпания группового варианта переходит к индивидуальным ReadProperty.
- Если RPM service не объявлен, сразу используется индивидуальный ReadProperty.
- Ошибка отдельного свойства остаётся записью с ошибкой; она не превращается в нулевое/пустое успешное значение.

**AVIC transport:** при наличии у устройства `segmentation-transmit` C Worker отправляет один RPM-запрос с флагом `segmented-response-accepted`, принимает сегментированный ComplexACK, подтверждает окна SegmentACK и передаёт декодеру только полностью собранный ответ. Reassembly ограничен 60 000 байтами и 64 заявленными сегментами; при превышении/ошибке Learn переходит к адаптивным RPM-группам и ReadProperty fallback. Сам RPM request остаётся unsegmented, что соответствует обычному Learn: сегментируется ответ сервера. Счётчик фактически собранных ComplexACK добавлен в диагностический результат и E2E-лог.

### Niagara lazy tree and existing-point identity

- BDiscoveryPoint имеет четыре уровня: OBJECT=0, PROPERTY=1, ARRAY=2, ELEMENT=3.
- Раскрытие OBJECT вызывает чтение discovery properties для конкретного Object Identifier.
- Раскрытие ARRAY запрашивает дочерние элементы по точным BACnet array indices; индекс 0 используется для чтения количества элементов и не является дочерним элементом.
- PointLearn.getChildren() вызывает новый discover() для раскрываемой строки. Ошибка раскрытия логируется и не должна подменяться фиктивным набором детей.
- PointLearn.isExisting() считает точку существующей только при совпадении BACnet Object Identifier, Property Identifier и Array Index у BBacnetProxyExt. Одного совпадения имени или Object Identifier недостаточно.
- PointLearn.toTypes() выбирает допустимый тип ControlPoint по ASN type/PropertyInfo; неизвестный тип не должен автоматически становиться writable без проверки metadata.

AVIC parity contract: сохранять эти уровни и identity в Rust discovery model; HTML5 раскрывает узел через Engineering API, Rust повторно проверяет device/worker generation и параметры запроса, C выполняет только wire I/O. Import должен использовать тройку (object_type, object_instance, property_id, array_index) для существующей BACnet proxy binding.

## Point Discovery: RPM и fallback

1. Если устройство не объявляет `readPropertyMultiple`, Niagara читает индивидуально required properties объекта.
2. Если RPM вызов выбрасывает `BacnetException` или возвращает null, Niagara также переходит к индивидуальному чтению required properties.
3. Если RPM-ответ содержит результат с property ID `ALL` (8), Niagara отказывается от этого RPM набора и повторно читает required properties индивидуально. В штатном случае это error result для `ALL`, но bytecode проверяет сам property ID, а не только флаг ошибки.
4. Ошибка доступа к отдельному свойству в RPM-ответе не превращается в значение. Niagara формирует отдельную discovery row с именем свойства и текстом ошибки доступа.
5. Для свойства с известным `PropertyInfo` значение декодируется по его declared type; если metadata отсутствует, используется общий ASN decoder.
6. При индивидуальном чтении неизвестное свойство получает placeholder `?n/a?`; исключение чтения даёт placeholder `???`. Эти placeholders не являются достоверными значениями устройства.

AVIC должен сохранять различие между fallback причины, ошибкой доступа отдельного свойства, отсутствующей metadata и ошибкой декодирования. Нельзя подменять ошибку значением 0, false, null или default.

## Array / constructed elements

- Niagara строит ссылки на дочерние элементы с BACnet property array index каждого discovery child.
- При RPM чтении элементов формирует отдельные `NBacnetPropertyReference(propertyId, arrayIndex)` для каждого child.
- Если RPM сервис не поддержан, читает каждый child отдельно через ReadProperty с точным array index.
- Для declared property type использует соответствующий typed decoder; без него — общий ASN decoder.
- Ошибка декодирования отдельного элемента оставляет placeholder `???`; BACnet exception на RPM запросе элементов журналируется. В bytecode этого пути нет перехода к индивидуальному fallback при исключении RPM; индивидуальное чтение используется, когда сервис изначально не объявлен.

## Facets: фактическая таблица Niagara

Статический initializer `BacnetDiscoveryUtil` задаёт следующие property ID наборы:

| BACnet Object Type | Facet property IDs |
|---:|---|
| 0, 1, 2, 45, 46, 48 | 106, 69, 65, 117 |
| 3, 4, 5 | 4, 46 |
| 13, 14, 19 | 110 |
| остальные | пустой набор |

Для каждого facet property Niagara выполняет отдельный ReadProperty и передаёт декодированные данные в `addFacet`. Ошибка transaction-level чтения прерывает обработку оставшихся facet properties для этого объекта; отдельные ASN / decoding ошибки журналируются и не должны превращаться в выдуманные facet значения.

Дополнительно `BBacnetDiscoverPointsJob.doDiscoverFacets` добавляет `priPV` только для object types 2 (Analog Value), 5 (Binary Value), 19 (Multi-state Value). Проверка вызывает ReadProperty для Priority_Array (property ID 87), array index 0. Валидный Object Identifier обязателен; исключение даёт false.

**Важно:** успешное чтение Priority_Array не означает, что команда разрешена. Для commandability AVIC отдельно проверяет свойства, права, Out_Of_Service, priority ownership, command write result и readback.

## Что добавлено в AVIC

В `avic-engineering-core/src/bacnet_manager_contract.rs` добавлены native Rust contracts:

- решение RPM / individual-read fallback с отдельными причинами;
- disposition для появления результата ALL (property ID 8);
- структура результата свойства с сохранением property access error отдельно от значения;
- проверка массива индексов;
- таблица facet property IDs и контракт проверки Priority_Array.

Это пока контракты модели, не доказательство, что все ветви подключены к C BACnet/IP и MS/TP workers.

## Оставшиеся проверки

- Привязать эти disposition к реальному IPC/ответам C worker; не создавать фиктивные IPC command names.
- Проверить обработку частичного RPM ответа и несоответствия числа результатов числу property references.
- Проверить все constructed / choice / list / any декодеры на golden vectors.
- Подключить discovery rows и error statuses к единому Rust Point Manager и HTML tree.
- Выполнить `cargo fmt --check`, `cargo test`, clippy, Linux/Windows CI и BACnet simulator E2E. До получения результатов статус остаётся unverified.


## Уточнение по BACnet Property Identifier 8

Важная терминологическая проверка: property ID 8 — это стандартный BACnet `ALL`, а не `Property_List`. `Property_List` имеет ID 371. Niagara отправляет RPM с `ALL` (8); если устройство возвращает результат с property ID 8 (обычно error result для `ALL`), Niagara повторяет required-property reads индивидуально. Тот же признак уже заложен в C Worker: `rpm_all_saw_all` отмечает именно ответ по `PROP_ALL`, а общий RPM результат не принимается при этом признаке; C worker ставит его независимо от status этого результата. AVIC Rust contract теперь использует имя `BACNET_PROPERTY_ALL`, чтобы не смешивать эти два свойства.

### Niagara PointLearn.toTypes parity

The Workbench now exposes the exact Niagara PointLearn.toTypes() candidate sequence from bacnet-wb.jar. The mapping uses the discovered property's ASN type and Niagara property type, the BACnet object type, and the selected positive array element index. It preserves Niagara's candidate order (writable-first for object types 1/4/14, point-first otherwise), the special BinaryPv enum-to-Boolean candidates, ARRAY-specific object-type ordering, and the early exits for NULL, constructed data, LIST, and ARRAY nodes without a positive element index. These are type suggestions only: AVIC still requires explicit scalar, dimension, and unit selection and does not silently enable BACnet writes merely because Niagara lists a writable candidate.
