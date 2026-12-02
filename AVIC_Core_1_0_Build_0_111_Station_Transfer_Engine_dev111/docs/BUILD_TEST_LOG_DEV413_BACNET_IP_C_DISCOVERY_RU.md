# DEV413 — BACnet/IP C Worker Who-Is/I-Am Discovery

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: IMPLEMENTED / COMPILE AND EXACT-HEAD CI PENDING / NOT ACCEPTED

## Реализовано в C Worker

- I-Am callback зарегистрирован напрямую в BACnet Stack через `apdu_set_unconfirmed_handler(SERVICE_UNCONFIRMED_I_AM, ...)`.
- I-Am разбирается length-aware API `bacnet_iam_request_decode()` из закреплённого upstream BACnet Stack.
- Who-Is отправляется C Worker через `Send_WhoIs(low, high)`.
- IPC-команда `discover` имеет строгий allowlist: `low_device_instance`, `high_device_instance`, `timeout_ms`, `max_devices`.
- Device Instance range проверяется в пределах 0..4194303; timeout 100..10000 ms; max_devices 1..128.
- Каждый принятый I-Am повторно проверяется на попадание в запрошенный Device Instance range; unsolicited/out-of-range I-Am не попадает в результат.
- Длины source MAC и routed address проверяются до сравнения/сериализации.
- Результаты ограничены фиксированным массивом; нет heap growth от количества I-Am.
- Собираются Device Instance, max APDU, segmentation, vendor ID, BACnet source network/MAC/address.
- Дубликат того же Device Instance с тем же BACnet source не добавляется повторно.
- Одинаковый Device Instance с разными источниками отмечается как address conflict.
- При достижении лимита ответов scan останавливается и возвращает `complete=false`, `overflow=true`; молчаливое усечение не заявляется как полный результат.
- Discovery read-only и выполняется внутри C Worker; Python не разбирает BACnet кадры и не открывает BACnet transport.

## Simulator acceptance изменён

В интеграционном сценарии добавлены:
- отказ неизвестного поля в discover payload;
- реальный Who-Is диапазона Device Instance 123..123;
- проверка получения I-Am для Device Instance 123 от запущенного pinned bacserv;
- проверки bounded result shape и наличия max_apdu/vendor_id;
- последующие ReadProperty ACK, BACnet Error и STOP v1 с обновлённой sequence.

Architecture Gate проверяет маркеры реализации, simulator acceptance и последовательность STOP.

## Границы и риски

- Это BACnet/IP discovery; BACnet MS/TP discovery не реализован и остаётся отдельным C Worker.
- Manufacturer/model/name не выводятся из vendor_id эвристически. Это требует последующего ReadProperty enrichment с сохранением evidence.
- IPC discover пока возвращает bounded synchronous result, а не потоковые асинхронные события в Rust Station Runtime. Direct Worker Data Plane ingress остаётся отдельным этапом.
- Историческая реализация DEV413 учитывала время количеством 100 ms receive slices; DEV415 заменяет этот расчёт на монотонный elapsed-time deadline и проверяет его simulator harness.
- Проверки на Windows/Linux, C compiler warnings-as-errors, simulator execution и exact-HEAD CI ещё не выполнены в рамках этого изменения.
- Код не объявляется production-ready или принятым до CI, fault-injection, Supervisor/Data Plane integration и hardware acceptance.

## Статус

DEV413: IMPLEMENTED, BUILD/TEST PENDING.  
BACnet/IP Discovery: NOT ACCEPTED.  
BACnet MS/TP: NOT OPERATIONAL.
