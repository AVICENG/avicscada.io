# DEV439 — BACnet/IP typed value completeness: DATE, TIME, OBJECT_ID

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: SOURCE + TESTS COMMITTED / EXACT-HEAD CI PENDING / NOT ACCEPTED

## Изменение

Расширен C value codec BACnet/IP. Ранее он принимал NULL, BOOLEAN, UNSIGNED, SIGNED, REAL, DOUBLE, ENUMERATED, CHARACTER_STRING, OCTET_STRING и BIT_STRING, но отклонял три базовых BACnet application tag, которые встречаются в свойствах объектов:

- DATE — возвращает структурированные year/month/day/weekday;
- TIME — hour/minute/second/hundredths;
- OBJECT_ID — object_type/instance.

Сырые байты по-прежнему сохраняются в raw_hex. Декодирование остаётся строго length-aware: ровно одно значение должно занимать весь application_data buffer; context-specific и trailing bytes не принимаются. Никаких эвристик по типу или преобразований единиц не добавлено.

## Тесты

Обновлён native C codec test:
- валидная DATE (2026-12-02, weekday 3);
- валидная TIME (14:35:48.25);
- валидный OBJECT_ID (Analog Input, instance 42);
- существующие malformed/truncated/trailing-data regressions сохранены.

Ожидаемая строка теста: `bacnet_value_codec=passed types=13 malformed_rejected=2`.

## Архитектурные границы и незакрытые работы

- Изменение только в C BACnet/IP Worker codec; Python не декодирует BACnet APDU.
- Это не добавляет WriteProperty, ReadPropertyMultiple, COV, segmentation или BBMD/Foreign Device.
- Не меняет Rust Supervisor, STOP lifecycle, Data Plane или command ownership.
- Тесты не объявляются пройденными до завершения Linux/Windows и sanitizer CI на exact HEAD.
- BACnet/IP остаётся NOT ACCEPTED до полного протокольного, Supervisor/Data Plane, fault/soak и hardware acceptance.
