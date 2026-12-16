# BACnet: verified Niagara Point Discovery behavior

Статус: поведение сверено с bytecode классов из `bacnet-rt.jar`; реализация AVIC в Rust-контракте начата, но ещё не подтверждена запуском cargo test и C-worker E2E.

## Проверенные классы

- `com.tridium.bacnet.job.BBacnetDiscoverPointsJob`
- `com.tridium.bacnet.job.BBacnetDiscoverJob`
- `com.tridium.bacnet.job.BacnetDiscoveryUtil`

Методы проверены через `javap -p -c`, включая `discoverProperties`, `buildPropertyChildren`, `discoverElements`, `doDiscoverFacets`, `checkForPriorityArray`, `discoverFacets`, `getFacetProps` и статическую инициализацию facet map.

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

Дополнительно `BBacnetDiscoverPointsJob.doDiscoverFacets` добавляет `priPV` только для object types 2 (Analog Output), 5 (Binary Output), 19 (Multi-state Output). Проверка вызывает ReadProperty для Priority_Array (property ID 87), array index 0. Валидный Object Identifier обязателен; исключение даёт false.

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
