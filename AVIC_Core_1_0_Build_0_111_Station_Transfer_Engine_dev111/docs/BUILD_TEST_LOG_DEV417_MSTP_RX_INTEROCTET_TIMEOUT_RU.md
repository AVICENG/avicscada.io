# DEV417 — MS/TP RX inter-octet timeout recovery

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: SOURCE IMPLEMENTED / REGRESSION CASES ADDED / EXECUTION AND EXACT-HEAD CI NOT VERIFIED / WORKER NOT OPERATIONAL

## Изменение

- Добавлен явный API `avic_mstp_rx_parser_abort_partial()` для serial RX layer: после истечения межбайтового таймаута он сбрасывает только незавершённый кандидат кадра.
- Счётчики parser сохраняются; прерванный кандидат учитывается как malformed frame. Вызов на пустом parser ничего не меняет.
- Добавлены regression cases: timeout посреди кадра, сброс состояния, приём следующего корректного кадра и idle timeout no-op.
- API не вызывает таймер и не открывает serial port: решение о timeout и monotonic clock принадлежат будущему RS-485 HAL/MAC layer.

## Архитектурные ограничения

- Это recovery primitive, не Token Passing FSM и не рабочий MS/TP Worker.
- Не реализованы Tno_token/Treply_timeout/Tusage_timeout, Poll For Master, Reply-To-Poll scheduling, token ring maintenance, RS-485 HAL, Rust SerialLease, Host lifecycle или Station Runtime Data Plane.
- Worker entrypoint остаётся fail-closed (exit 78). Никакой production readiness не заявляется.

## Проверки

- Regression source добавлен, но в этом изменении локальный CMake/CTest запуск не выполнялся.
- Exact-HEAD Linux/Windows CTest и sanitizer результаты ожидаются от CI; до их завершения pass не засчитывается.
- Аппаратные RS-485, unplug/reconnect, inter-octet jitter и multi-master tests отсутствуют.

## Следующий шаг

DEV418: определить и реализовать тестируемый MAC event/state transition core на основании проверенных нормативных таймингов BACnet MS/TP; до включения protocol loop сверить CRC и frame behavior с независимыми нормативными vectors и закрыть upstream license gate.
