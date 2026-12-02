# DEV411 — строгая схема BACnet/IP ReadProperty

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: IMPLEMENTED / exact-HEAD CI NOT YET VERIFIED

## Реализовано

- В BACnet/IP C Worker добавлен отдельный allowlist для payload команды `read`.
- Разрешены только `host`, `device_instance`, `object_type`, `object_instance`, `property_id`, `timeout_ms`.
- Любое дополнительное поле отклоняется до отправки BACnet-запроса с `read_error / INVALID_READ`.
- Проверка не меняет wire envelope, scope/generation fencing, протокольную ReadProperty обработку или STOP v1.
- Это исключает незадекларированные параметры и скрытые переключатели поведения на границе IPC.

## Acceptance добавлен

Simulator integration теперь перед фактическим ReadProperty ACK отправляет запрос с неизвестным `unreviewed_option` и требует `INVALID_READ`. Затем выполняет обычный ReadProperty ACK, BACnet Error и STOP v1. Нумерация sequence обновлена последовательно.

Architecture Gate проверяет наличие строгого read validator, его вызов и simulator regression marker; также обновлена ожидаемая sequence STOP запроса.

## Архитектурная граница

- BACnet/IP остаётся отдельным C Worker.
- Worker остаётся read-only; write не включён.
- Rust Supervisor остаётся единственным владельцем process lifecycle.
- Никакого Supervisor telemetry proxy или C Worker disk WAL/spool не добавлено.
- Direct Worker Data Plane v1, Rust Host Control dynamic registration, Discovery/I-Am event pipeline, COV, ReadPropertyMultiple/segmentation, BBMD/Foreign Device и hardware acceptance не реализованы этим изменением.
- BACnet MS/TP остаётся отдельным NOT_READY foundation; этот DEV не выдаёт его за рабочий драйвер.

## Проверка

Изменения записаны в исходники и Architecture Gate. На момент записи exact-HEAD CI ещё не завершён; результат тестов не заявляется как passed. Требуются Linux и Windows BACnet/IP CI, Architecture Gate и связанные Rust/Core checks на одном точном HEAD.

## Статус

DEV411: IMPLEMENTED, TESTED pending exact-HEAD CI, ACCEPTED: NO.  
BACnet/IP: NOT ACCEPTED.  
BACnet MS/TP: NOT OPERATIONAL.
