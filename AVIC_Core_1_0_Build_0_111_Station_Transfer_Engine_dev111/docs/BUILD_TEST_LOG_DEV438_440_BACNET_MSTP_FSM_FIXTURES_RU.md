# DEV438–DEV440 — BACnet MS/TP FSM regression fixtures

Дата: 2026-12-02  
PR: #143 (Draft)

## DEV438 — согласование старого FSM test fixture

После добавления строгой корреляции unicast reply по source MAC найден устаревший fixture в `tests/test_mstp_fsm.c`: запрос был отправлен на MAC 12, но положительный ответ в тесте не указывал source address. Исправлено: source ответа теперь явно равен 12. Это тестовая правка, не изменение runtime semantics.

## DEV439/DEV440 — проверка диапазона MAC

Проверен существующий frame codec: комментарий в `src/mstp_frame.c` фиксирует адресное пространство MS/TP 0..254, 255 — broadcast; MAC выше 127 могут использоваться slave stations. Поэтому экспериментальное сужение всех адресов до 0..127 было признано неверным и полностью отменено в DEV440.

Сохранено:
- source 255 запрещён;
- destination 255 допускается только по broadcast правилам;
- unicast destination 0..254 остаётся допустимым, включая slave MAC 200/254;
- тесты снова явно подтверждают допустимость source 200 и queued unicast destination 254.

## DEV437 — REPLY_POSTPONED

Добавлен positive case: REPLY_POSTPONED от ожидаемого target MAC доставляется как допустимый ответ и переводит FSM в DONE_WITH_TOKEN.

## Проверка

- GitHub Contents API подтвердил наличие всех 15 C source/header файлов и 8 C test files в каталоге Worker.
- CMake source/test target names сопоставлены с деревом.
- Изменённые fixtures статически сверены с новым source-MAC matching behavior.
- CMake configure/build/CTest и sanitizer runs для exact HEAD пока не получены. Ни один тест не заявляется пройденным на текущем HEAD.
- Worker entrypoint остаётся fail-closed; UART/RS-485, DE/RE, Rust Serial Lease, Supervisor dynamic lifecycle и Station Runtime ingress не реализованы/не приняты.

## Граница готовности

FSM/codec/test sources: IMPLEMENTED (build pending).  
CI workflow definition: IMPLEMENTED in PR #144 (activation pending base merge).  
Physical MS/TP Worker: NOT OPERATIONAL / NOT ACCEPTED.
