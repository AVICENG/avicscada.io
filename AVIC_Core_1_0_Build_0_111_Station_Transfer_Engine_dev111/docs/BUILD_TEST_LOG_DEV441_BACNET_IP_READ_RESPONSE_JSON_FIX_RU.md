# DEV441 — BACnet/IP ReadProperty response JSON arity fix

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: FIX COMMITTED / SIMULATOR AND CI EXECUTION PENDING

## Найденный дефект

В DEV440 в ReadProperty response добавлено поле `array_index`, но format string `json_pack` сохранил только пять integer slots при шести передаваемых integer-полях. Это могло привести к ошибке сборки JSON результата после валидного BACnet ACK.

## Исправление

Format string расширен до шести integer slots:
- device_instance
- object_type
- object_instance
- property_id
- array_index
- application_data_length

Typed value остаётся отдельным owned JSON object.

## Дополнительная регрессия

Simulator acceptance расширен проверкой array_index = 4294967296. Значение выше UINT32_MAX должно быть отклонено как INVALID_READ до отправки BACnet запроса.

## Проверки и ограничения

- Исправление внесено в C BACnet/IP Worker.
- Simulator test source обновлён, но не объявляется выполненным.
- Требуется exact-HEAD Linux + Windows CI, sanitizer run и simulator integration.
- RPM, COV, segmentation, BBMD/Foreign Device и Supervisor/Data Plane acceptance остаются отдельными незакрытыми задачами.
