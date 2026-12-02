# DEV416 — BACnet MS/TP bounded frame codec foundation

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: SOURCE IMPLEMENTED / UNIT TESTS ADDED / EXACT-HEAD CI PENDING / WORKER NOT OPERATIONAL

## Реализовано

Добавлен независимый pure-C модуль кадрирования MS/TP, не зависящий от upstream BACnet Stack и ОС serial API:

- bounded maximum data field: 501 bytes;
- preamble validation: 0x55 0xFF;
- frame types 0..7: Token, Poll For Master, Reply To Poll For Master, Test Request, Test Response, BACnet Data Expecting Reply, BACnet Data Not Expecting Reply, Reply Postponed;
- source MAC 0xFF rejected; destination broadcast 0xFF permitted;
- header CRC-8 using polynomial X^8 + X^7 + 1 and data CRC-16-CCITT using polynomial X^16 + X^12 + X^5 + 1, with standard reflected implementation and least-significant data CRC octet first;
- optional single trailing 0xFF pad octet accepted; arbitrary trailing data rejected;
- exact frame-length validation, truncated/trailing bytes rejection;
- bounded caller-provided output and decode storage; no heap allocation;
- invalid frame type, invalid data lengths and control-frame payload rejected;
- CMake target and dedicated CTest target integrated;
- Architecture Gate now checks source, target integration and regression cases.

## Regression cases

Добавлены round-trip tests for data/token frames and negative tests for:
- header CRC corruption;
- data CRC corruption;
- truncated frame;
- bad preamble;
- unknown frame type;
- broadcast source;
- payload on Token;
- empty/oversized data frame;
- too-small output/decode buffers;
- optional 0xFF pad acceptance and non-0xFF trailing byte rejection;
- incremental parser не включает optional pad в decoded frame; idle 0xFF отбрасывается как не относящийся к следующему preamble byte.
- null argument.

## Архитектурные границы

- Это frame codec foundation, а не полный MS/TP MAC/FSM.
- Не реализованы Token Passing FSM, Poll For Master timing, Reply-To-Poll-For-Master scheduling, retry windows, Tusage_timeout/Treply_timeout/Tno_token, RS-485 HAL, OS serial open/configure/close, Supervisor SerialLease, process lifecycle IPC и Worker Data Plane v1 admission.
- BACnet MS/TP executable по-прежнему fail-closed и возвращает 78; никакой рабочий serial transport не заявляется.
- Не включается upstream BACnet Stack до завершения file-level license review.
- Hardware acceptance и timing/jitter validation отсутствуют.

## Проверки

- Исходники, CMake и тесты внесены в PR #124.
- Linux/Windows build, CTest, ASan/UBSan и exact-HEAD CI ожидают GitHub Actions.
- До получения результатов CI тесты не объявляются пройденными.

## Статус

MS/TP frame codec: IMPLEMENTED IN SOURCE / CI PENDING.  
MS/TP Worker: NOT OPERATIONAL / NOT ACCEPTED.  
PR #124 remains Draft.
