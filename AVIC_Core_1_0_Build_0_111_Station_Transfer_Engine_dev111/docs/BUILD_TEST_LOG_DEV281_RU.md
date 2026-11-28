# DEV281 — BACnet C Worker bindings adapter

Дата: 28.11.2026
Ветка: drivers/bacnet-c-worker-adapter-dev281
База: DEV280 BACnet typed codec branch

## Что добавлено

1. Добавлен BacnetCWorkerPointAdapter; использует существующий IPC process supervisor RustDriverWorker как общий транспортный супервизор, но запускает самостоятельный BACnet C executable. Это не переключение BACnet на Rust protocol engine.
2. Создаётся один отдельный Worker на уникальную пару IPv4 endpoint + Device Instance; несколько bindings одного устройства используют общий процесс.
3. Каждый ReadProperty ограничен точным binding: object_type, object_instance, property_id. Не читается Object_List и не опрашиваются не связанные с проектом объекты.
4. Python boundary повторно проверяет typed_value, тип JSON, конечность чисел, формат HEX и длину BitString.
5. Scale/offset применяется только к числовым типам. Boolean и прочие типы не преобразуются в float.
6. Добавлена отдельная регистрация бинарного файла register_bacnet_c_worker_command; путь проверяется как абсолютный существующий файл и executable на POSIX.
7. Driver Manager разрешает engine="c" только при явном выборе и зарегистрированном BACnet C Worker. Отсутствие бинарника приводит к ошибке запуска, без скрытого fallback.
8. Пока Status_Flags не читается, успешные значения публикуются с качеством UNCERTAIN. Нельзя объявлять GOOD без проверки fault/out_of_service/overridden.
9. Добавлены Python тесты адаптера и Driver Manager: группировка worker-процессов, point bindings, typed values, malformed payload, array-index rejection, явный C engine и запрет fallback.

## Ограничения

- Worker C пока не читает Status_Flags; качество успешных samples остаётся UNCERTAIN.
- Нет array_index, RPM, segmentation, discovery event stream и автоматического restart/recovery.
- Нет интеграционного BACnet simulator ACK/Error теста именно для C Worker.
- Нет аппаратной приёмки.
- Не меняется default engine; Python/Rust BACnet пути сохраняются.

## Проверки

- DEV281 Python тесты добавлены в общий pytest suite; PR #15 запускает полный CI.
- Унаследованный native build на DEV280 выявил недостающий include path для codec test и невозможное сравнение uint8_t > 256; оба дефекта исправлены в DEV281 base update и ожидают повторной CI проверки.
- Ветка DEV280 CI отдельно проверяет C11 native build, CTest codec tests и Linux ASan/UBSan/LSan. До получения зелёного результата не считаем C Worker build acceptance завершённым.
- Локальные тесты в этой сессии не выполнялись.

## Следующий этап DEV282

Добавить ReadProperty Status_Flags в C Worker и adapter, проверку качества (out_of_service → DISABLED; fault → BAD_COMMUNICATION; overridden/неизвестные flags → UNCERTAIN; нормальные flags → GOOD), затем негативные IPC тесты и simulator ACK/Error.
