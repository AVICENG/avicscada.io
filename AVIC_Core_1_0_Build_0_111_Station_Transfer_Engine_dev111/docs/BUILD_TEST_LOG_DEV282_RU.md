# DEV282 — BACnet Status_Flags и AlarmService

Дата: 28.11.2026
Ветка: drivers/bacnet-c-worker-quality-dev282
База: DEV281 BACnet C Worker bindings adapter

## Что добавлено

1. BACnet C Worker уже умел ReadProperty для произвольного разрешённого property id и декодировал BitString; DEV282 подключает свойство Status_Flags (111) на уровне adapter.
2. Status_Flags читается один раз на объект за один poll cycle; bindings одного объекта используют общий результат.
3. Проверяется ровно четыре Boolean flags. Любая ошибка чтения, неправильный тип или неправильная длина даёт UNCERTAIN, а не GOOD.
4. Quality mapping:
   - out_of_service (bit 3) → DISABLED
   - fault (bit 1) → BAD_COMMUNICATION
   - overridden (bit 2) → UNCERTAIN
   - все три false → GOOD
   - отсутствующие/невалидные flags → UNCERTAIN
5. in_alarm (bit 0) направляется в Core AlarmService: создаётся/обновляется стабильная тревога bacnet.in_alarm; после сброса флага тревога переводится в RETURNED_TO_NORMAL / NORMAL штатным автоматом AlarmService.
6. Ошибка чтения Status_Flags сохраняется отдельно в diagnostics; успешное чтение Present_Value не отбрасывается, но качество остаётся UNCERTAIN.
7. Добавлены тесты всех quality states, AlarmService raise/return-to-normal и поведения при недоступном Status_Flags.

## Ограничения

- Status_Flags выполняется отдельным ReadProperty после значения; RPM ещё не реализован.
- Нет Array Index, RPM, segmented APDU, discovery stream, автоматического restart/recovery и аппаратной приёмки.
- Driver Manager C engine остаётся только явным opt-in; Python/Rust пути не удаляются и fallback отсутствует.

## Проверки

- DEV282 тесты добавлены в общий pytest suite; CI ожидается после открытия PR.
- DEV280 native CI выявил CTest include-path и невозможное uint8 comparison; исправления отправлены в DEV279 и DEV281 ветки, повторная проверка ожидается.
- Локальные тесты в этой сессии не выполнялись.

## Следующий этап DEV283

IPC negative acceptance, BACnet simulator ReadProperty ACK/Error на самом C Worker, а также restart/recovery с generation fencing и bounded backoff.
