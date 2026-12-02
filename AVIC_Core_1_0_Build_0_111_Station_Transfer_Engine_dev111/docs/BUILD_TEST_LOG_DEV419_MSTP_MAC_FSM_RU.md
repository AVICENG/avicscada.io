# DEV419 — pure-C MS/TP master MAC transition engine

Дата: 2026-12-02  
PR #124: Draft  
Статус: SOURCE IMPLEMENTED / REGRESSION SOURCE ADDED / EXACT-HEAD CI NOT VERIFIED / WORKER NOT OPERATIONAL

## Что реализовано

- Добавлено отдельное pure-C ядро `mstp_fsm.c/.h` с девятью состояниями Master Node FSM.
- Реализованы переходы INITIALIZE, IDLE, USE_TOKEN, WAIT_FOR_REPLY, DONE_WITH_TOKEN, PASS_TOKEN, NO_TOKEN, POLL_FOR_MASTER и ANSWER_DATA_REQUEST.
- FSM не вызывает UART/RS-485, не открывает COM/TTY и не выполняет системные таймеры. На вход получает монотонные elapsed-time snapshots и события; на выход выдаёт одно действие для внешнего executor.
- Действия явно разделены: SEND_TOKEN, SEND_POLL_FOR_MASTER, SEND_REPLY_TO_POLL, SEND_QUEUED_FRAME, SEND_REPLY, SEND_REPLY_POSTPONED, DELIVER_FRAME, REQUEST_FAILED, DROP_TOKEN.
- Добавлены сценарные тесты: acquire token, confirmed send/reply, token maintenance poll, PFM reply, token retry, successor loss, sole-master path, reply timeout, null arguments.

## Нормативная основа

Переходы сверялись с ISO 16484-5:2017 Clause 9.5.6.1–9.5.6.9 (Master Node FSM). Порядок guards и действия отражают описанные переходы, включая TokenCount/Npoll, FrameCount/Nmax_Info_Frames, RetryCount/Nretry_token, Tno_token/Tslot, Tusage_timeout и Treply_timeout.

## Ограничения и safety

- Это pure transition core, не серийный протокол-движок: RX parser пока не подключён к FSM, action executor отсутствует.
- Caller обязан подавать monotonic elapsed values, event counts и валидированные кадры; этот модуль не подтверждает физическую передачу.
- Требуется расширить тесты до полного pairwise/transition matrix и проверить corner cases: duplicate/foreign frames, multiple-token synchronization, address wrap at Max_Master, receive-error precedence, timing exact-boundaries.
- RS-485 HAL, Rust-owned SerialLease, Supervisor Host Control lifecycle, direct Station Runtime Data Plane и аппаратные tests не реализованы.
- Entrypoint остаётся fail-closed (exit 78). Не объявлять Worker operational/accepted.

## Проверки

- Добавлен отдельный CTest target `avic_bacnet_mstp_fsm_tests`.
- Exact-head Linux/Windows CI не завершён; локальный CMake/CTest не заявляется.
- Hardware/soak/fault-injection acceptance отсутствует.

## Следующий этап

DEV420: расширить таблицу переходов и тесты по всем guards, исправить любые отклонения по clause review, затем разработать serial HAL interface поверх Rust-owned inherited/approved handle. Только после этого разрешать связку RX parser → FSM → action executor.
