# DEV424 — Atomic rejection regression for BACnet MS/TP FSM

Дата: 2026-12-02  
Статус: SOURCE UPDATED / CI PENDING / NOT ACCEPTED

## Изменение

Расширен тест `test_mstp_fsm.c` для четырёх malformed decoded-frame сценариев DEV423:
- одновременно выставлены valid и invalid frame flags;
- source MAC 128;
- destination MAC 254;
- неизвестный frame enum.

Теперь каждый негативный сценарий проверяет не только отказ FSM, но и побайтное сохранение полного объекта FSM и output sentinel. Это фиксирует контракт: malformed metadata отклоняется до любых побочных эффектов, включая изменение output.

## Границы

Изменён только regression test. Протокольная реализация, serial HAL, Serial Lease и worker lifecycle не менялись. Worker остаётся fail-closed и не считается operational.

## Проверка

- Исходник теста обновлён.
- CMake/CTest, ASan/UBSan и Windows CI должны быть подтверждены по exact HEAD.
- До получения CI зелёный статус не заявляется.

Commit: `d08c14faaee5f75ef300255320a8a9dae894eda9`.
