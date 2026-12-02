# DEV423 — BACnet MS/TP FSM fail-closed input validation

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: SOURCE IMPLEMENTED / REGRESSION SOURCE ADDED / EXACT-HEAD CI PENDING / WORKER NOT OPERATIONAL

## Изменение

- Pure-C Master Node FSM теперь до выполнения переходов проверяет метаданные входящего кадра, если parser сообщает `received_valid_frame`.
- Противоречивая пара `received_valid_frame=true` и `received_invalid_frame=true` отклоняется.
- Отклоняются source address вне 0..127, destination address вне 0..127 и не равный broadcast 255, а также неизвестные/вне диапазона frame type.
- Проверка выполняется до записи output и до изменения FSM state/counters; ошибочный вход возвращает false.
- Добавлены C regression cases для конфликтующих флагов, source 128, reserved destination 254 и неизвестного frame enum; тесты проверяют отсутствие изменения state/frame_count.
- Изменения ограничены pure-C MS/TP FSM и его unit tests. Никакого UART/RS-485 доступа, serial ownership или запуска протокольного цикла не добавлено.

## Архитектурная сверка

- Parser остаётся единственным источником validated frame metadata; FSM не повторно разбирает wire bytes.
- FSM не открывает COM/TTY и не получает права на serial handle.
- Rust Supervisor остаётся единственным владельцем process lifecycle и Serial Lease.
- Телеметрия должна идти Worker → Station Runtime Data Plane; Supervisor не становится telemetry proxy.
- Worker entrypoint остаётся fail-closed (exit 78), пока не будут готовы approved serial HAL, lease integration, Host Control lifecycle и Data Plane ingress.

## Изменённые файлы

- `native-workers/bacnet-mstp-c-worker/src/mstp_fsm.c`
- `native-workers/bacnet-mstp-c-worker/tests/test_mstp_fsm.c`

Кодовые коммиты:
- `3ad4cdac07aebf514c552c91fcf8b04a9bc88603`
- `8b8fd9144966c1bf17a8d541ae21669d4245fc7b`

## Проверки и ограничения

- Regression source добавлен; локальный CMake/CTest и sanitizer запуск в этой сессии не выполнялись.
- Exact-HEAD Linux/Windows CTest и ASan/UBSan должны завершиться успешно до зачёта тестов.
- Это не закрывает полный normative transition matrix, RS-485 HAL, Rust Serial Lease integration, Supervisor dynamic instance lifecycle, Station Runtime Data Plane, hardware acceptance, soak или fault injection.
- BACnet MS/TP остаётся NOT OPERATIONAL / NOT ACCEPTED. PR #124 остаётся Draft.
