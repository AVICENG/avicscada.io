# DEV431 — строгая семантика queued TX BACnet MS/TP

Дата: 2026-12-02  
PR #124 — Draft.

## Изменение
- Поле queued_frame_expects_reply теперь обязано соответствовать типу кадра.
- Ожидание ответа разрешено только для TEST_REQUEST и DATA_EXPECTING_REPLY.
- DATA_NOT_EXPECTING_REPLY и TEST_RESPONSE с флагом expects_reply=true отклоняются до изменения FSM/output.
- Добавлен атомарный регрессионный тест на противоречивую пару DATA_NOT_EXPECTING_REPLY + expects_reply=true.

## Проверки и границы
- Изменены pure-C FSM и unit test.
- Тестовый исходник обновлён; exact-HEAD Linux/Windows CTest и ASan/UBSan ещё не подтверждены.
- Реальный RS-485 HAL, Rust Serial Lease integration, Supervisor dynamic start/stop и Station Runtime Data Plane не входят в этот коммит.
- Worker entrypoint остаётся fail-closed. Hardware acceptance не заявляется.
