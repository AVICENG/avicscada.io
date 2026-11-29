# AVIC Core 1.0 — DEV294: BACnet/IP C Worker Who-Is/I-Am Discovery

Дата: 29.11.2026

## Цель

Перенести первичный BACnet/IP Discovery в C Worker на Steve Karg BACnet Stack. Не использовать Python BACnet protocol client как fallback.

## Реализовано в первом проходе

- C Worker регистрирует собственный I-Am handler вместо одного только `handler_i_am_bind`.
- Handler разбирает I-Am через официальный `bacnet_iam_request_decode`.
- Сохраняет подтверждённые поля: Device Instance, source IPv4, UDP port, Max APDU, segmentation и Vendor ID.
- Добавляет найденный endpoint в BACnet address binding cache для последующего ReadProperty.
- Обнаруживает повторяющиеся Device Instance с разных адресов и помечает конфликт; одинаковый Device Instance + endpoint дедуплицируется.
- IPC команда `discover` отправляет Who-Is через официальный `Send_WhoIs`, поддерживает необязательный диапазон Device Instance, timeout 100..30000 ms и лимит 1..512 ответов.
- Цикл приёма использует monotonic deadline, короткие интервалы приёма и обслуживание BACnet TSM/datalink timers.
- Добавлен `NativeDriverWorker.discover()` и публичный метод `BacnetCWorkerPointAdapter.discover()`.
- Обновлён native IPC smoke test: некорректный диапазон отклоняется; корректная ограниченная discovery команда возвращает структурированный список, не более заданного max_results.
- Обновлён реальный simulator integration test с pinned Steve Karg bacserv: C Worker отправляет Who-Is с диапазоном одного Device Instance, собирает I-Am и проверяет фактические IP/UDP endpoint и Vendor ID.
- После обнаружения тест выполняет ReadProperty Device Object для Object_Name, Vendor_Name, Model_Name и Firmware_Revision и проверяет BACnet character-string типы ответов.
- Реализован явный `array_index` в IPC ReadProperty: отсутствующее поле сохраняет прежний `BACNET_ARRAY_ALL`, индекс 0..BACNET_MAX_INSTANCE валидируется до отправки. Ответ отражает запрошенный индекс.
- Value codec дополнен строгим декодированием BACnet `OBJECT_ID` в пару `object_type` / `object_instance`.
- Simulator integration дополнен чтением Device Object `Object_List` property 76: индекс 0 (длина массива) и индекс 1 (первый Object Identifier), с проверкой типа и конкретного Device Object. Это пока проверка индексированного чтения, а не массовое перечисление всех элементов.

## Безопасность и ограничения

- Who-Is — read-only discovery; write операции не добавлялись.
- Ограничены timeout и число результатов; произвольные бесконечные сканирования запрещены.
- Vendor ID возвращается как сырой подтверждённый протокольный идентификатор. Adapter теперь передаёт его в общий `DeviceIdentityResolver` и добавляет в каждый результат отдельный блок `identity` с manufacturer/model, source, confidence и evidence. Известный BACnet Vendor ID 91 разрешается в Trend Control Systems; неизвестный ID остаётся UNKNOWN. Модель не выводится из Vendor ID и остаётся null до чтения свойства устройства.
- Добавлен unit test enrichment: известный Vendor ID, неизвестный Vendor ID, раздельные source/confidence и запрет угадывать модель.
- Сейчас discovery вызывается через один уже запущенный C Worker данного adapter instance. Нужна проверка на реальной сети, нескольких сетевых интерфейсах, VLAN/BBMD и маршрутизируемых BACnet сетях.
- После I-Am интеграционный сценарий теперь читает Object_Name, Vendor_Name, Model_Name и Firmware_Revision. Полный сбор всех `Object_List` элементов в единый инвентарь и пагинация по count пока не реализованы. Индексированный ReadProperty возвращает одно типизированное значение; вызывающая сторона должна сначала прочитать индекс 0, затем ограниченно запросить 1..count.
- CI предыдущего прохода выявил ошибку порядка объявления callback: `start_stack()` использовал `discovery_i_am_handler` до его объявления. Добавлен forward declaration; новая Linux/Windows сборка ожидается.
- Реальный контроллер/сегмент пока не проверен.

## Дополнение DEV294 — индексированный ReadProperty и Object_List

- IPC `read` принимает необязательный `array_index`; отрицательные, нецелые и значения выше `BACNET_MAX_INSTANCE` отклоняются до сетевого запроса.
- При отсутствии `array_index` поведение прежнее: `BACNET_ARRAY_ALL`.
- Декодер распознаёт BACnet application `OBJECT_ID`, не интерпретируя произвольные байты как объект.
- bacserv integration теперь проверяет `Object_List[0]` (unsigned count) и `Object_List[1]` (object identifier Device 123).
- Полный bounded enumeration `1..count`, обработка больших массивов/segmentation и объединение результатов в единый список — следующие задачи.

## Дополнение DEV294 — общий Device Identity

- BACnet Discovery adapter использует существующий `avic_core.network.identity.DeviceIdentityResolver`, отдельный resolver не создаётся.
- Каждый обнаруженный endpoint получает сериализованный блок identity; протокольный `vendor_id` сохраняется в исходной записи, а подтверждённые сведения и их происхождение вынесены отдельно.
- Модель, тип и прошивка не подставляются из Vendor ID. Их можно добавить только после успешного ReadProperty соответствующих свойств.
- Добавлен `tests/test_bacnet_c_worker_identity_dev294.py` для известного/неизвестного Vendor ID и отсутствующей модели.

## Тесты

В этой сессии локальные CMake/pytest не запускались. Native smoke test и bacserv integration обновлены, чтобы GitHub CI проверил IPC-команду на Linux/Windows native jobs и реальный I-Am ответ от BACnet server simulator. Предыдущий CI обнаружил недостающий forward declaration callback; исправление внесено. Новый Linux/Windows build и simulator integration ожидают повторного CI запуска.

## Статус

**DEV294 — IN PROGRESS / NOT ACCEPTED.** Реализован первый C Who-Is/I-Am Discovery API. Нужны компиляция Linux/Windows, native smoke, sanitizer, тест реальных I-Am ответов и повторная компиляция Linux/Windows, проверка реальных I-Am ответов и отдельная реализация Object_List array-index чтения и полного перечисления.


## CI finding — BACnet simulator did not return I-Am

- CI run `46241239622`: Linux BACnet C Worker and sanitizer builds passed; simulator integration failed because bounded Who-Is returned an empty device list for bacserv Device Instance 123.
- Анализ I-Am callback показал лишнее условие `src->len == 0`. Для прямого BACnet/IP источника достаточно валидного 6-байтового datalink MAC; длина routed ADR не должна отбрасывать пакет. Условие удалено, сохранена строгая проверка `mac_len == 6`, Device Instance, APDU, segmentation и result limit.
- Это диагностическая гипотеза, не подтверждённое исправление. Нужен новый Linux simulator integration run; если I-Am всё ещё отсутствует, следующим шагом будут трассировка UDP source/destination и диагностика DCC/broadcast/interface без ослабления проверки Device Instance.
