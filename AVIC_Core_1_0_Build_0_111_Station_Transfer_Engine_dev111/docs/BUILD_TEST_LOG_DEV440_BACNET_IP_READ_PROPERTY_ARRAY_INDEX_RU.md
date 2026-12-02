# DEV440 — BACnet/IP ReadProperty: array index

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: SOURCE + SIMULATOR ACCEPTANCE UPDATED / EXECUTION PENDING

## Реализация

C Worker ReadProperty теперь принимает необязательный `array_index`:
- если поле отсутствует, сохраняется прежнее поведение `BACNET_ARRAY_ALL`;
- если передано, принимается только целое число диапазона uint32;
- отрицательные значения, дробные/строковые значения и числа выше UINT32_MAX отклоняются до отправки APDU;
- индекс включён в tuple корреляции ACK: object type, object instance, property id и array index;
- фактический индекс возвращается в IPC read_result.

Протокольный обмен остаётся внутри BACnet C Worker. Python simulator только формирует IPC запросы и проверяет ответ, не исполняя BACnet.

## Acceptance обновлён

Simulator integration дополняется:
- отрицательный array_index должен завершиться INVALID_READ;
- ReadProperty Device.Object_List[1] должен вернуть типизированный OBJECT_ID;
- ответ обязан сохранить array_index=1;
- существующие обычный ReadProperty ACK и BACnet Error проверки остаются;
- STOP v1 sequence сдвинут после добавления нового запроса.

## Границы

- WriteProperty намеренно остаётся выключенным: C Worker не должен обходить AVIC Command Gateway/Engine (LEASE → ARB → VALID), RBAC, fencing, generation и interlock.
- ReadPropertyMultiple, COV, segmentation и BBMD/Foreign Device пока не реализованы этим изменением.
- Изменение не подтверждает Rust Supervisor lifecycle или direct Data Plane.
- Не объявлять simulator, sanitizer, Windows/Linux CI или hardware acceptance пройденными до запуска на exact PR HEAD.
