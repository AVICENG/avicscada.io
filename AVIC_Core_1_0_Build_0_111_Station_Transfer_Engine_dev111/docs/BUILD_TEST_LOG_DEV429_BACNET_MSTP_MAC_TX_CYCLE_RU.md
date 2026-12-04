# DEV429 — регрессионный цикл FSM → TX encoder для BACnet MS/TP

Дата: 2026-12-02

## Изменения

- Добавлен отдельный CTest `avic_bacnet_mstp_mac_tx_cycle_tests`.
- Тест инициализирует MAC FSM и проводит его из INITIALIZE в IDLE.
- Входящий TOKEN переводит станцию в USE_TOKEN.
- Очередной кадр DATA_EXPECTING_REPLY формирует действие SEND_QUEUED_FRAME и переводит FSM в WAIT_FOR_REPLY.
- Действие FSM передаётся в существующий `avic_mstp_tx_encode_action()`.
- Закодированный wire frame декодируется обратно и проверяется по типу, source/destination и точному payload.
- Моделируется корректный ответ адресованной станции; FSM должен перейти в DONE_WITH_TOKEN с DELIVER_FRAME.

## Архитектурные границы

Это детерминированная регрессия стыка FSM → TX encoder, а не serial execution loop и не работающий RS-485 Worker. Тест не выполняет UART I/O, не владеет COM/TTY, не реализует DE/RE direction control, baud-rate timing, Rust Serial Lease, Supervisor lifecycle/STOP v1 или Station Runtime Data Plane.

Никакой Python protocol path не добавляется. Исполняемый Worker остаётся fail-closed до реализации утверждённых runtime dependencies.

## Проверка

- Изменён CMake/CTest wiring с теми же строгими предупреждениями `-Wall -Wextra -Wpedantic -Werror` и MSVC `/W4 /WX`.
- **Результат исполнения теста: NOT RUN в этой среде.**
- Linux/Windows exact-head CI: не подтверждён.
- Hardware RS-485 acceptance: не выполнялся.

## Статус

SPECIFIED: FSM → TX encoder contract.

IMPLEMENTED: отдельная compiled C regression source и CTest registration.

TESTED: не подтверждено до запуска exact-head CI.

ACCEPTED: нет. BACnet MS/TP Worker остаётся NOT OPERATIONAL.