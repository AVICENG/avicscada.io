# DEV438–DEV440 — BACnet MS/TP FSM regression fixtures

Дата: 2026-12-02
PR: #143

## DEV438 — согласование FSM test fixture

После добавления строгой корреляции unicast reply по source MAC исправлен fixture: запрос отправляется на MAC 12, положительный ответ явно указывает source address 12.

## DEV439/DEV440 — нормативный диапазон MAC

MS/TP master and slave MAC address space is 0..254; 255 is broadcast only.
Нормативно: адресное пространство MS/TP 0..254, 255 — broadcast. Ограничение всех адресов диапазоном 0..127 было отменено: MAC выше 127 допустимы для slave stations.

Сохранено и проверяется:
- source 255 запрещён;
- destination 255 допускается только по broadcast rules;
- unicast destination 0..254 допустим, включая slave MAC 200/254;
- source 200 и slave destination 254 имеют положительные regression cases.

## DEV437 — REPLY_POSTPONED

Добавлен positive case: REPLY_POSTPONED от ожидаемого target MAC принимается как допустимый ответ и переводит FSM в DONE_WITH_TOKEN.

## Проверка и границы

- FSM/codec/test fixtures сверены с source-MAC correlation и диапазоном 0..254.
- Этот документ фиксирует протокольную семантику; он не является доказательством physical RS-485 acceptance.
- Worker entrypoint остаётся fail-closed. UART lifecycle loop, DE/RE turnaround, Supervisor dynamic lifecycle и Station Runtime ingress ещё не приняты.
- Physical MS/TP Worker: NOT OPERATIONAL / NOT ACCEPTED.
