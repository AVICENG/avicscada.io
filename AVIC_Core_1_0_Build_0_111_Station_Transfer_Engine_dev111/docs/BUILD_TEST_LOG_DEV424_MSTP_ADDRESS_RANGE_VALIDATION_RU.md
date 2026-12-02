# DEV424 — BACnet MS/TP strict MAC address range validation

Дата: 2026-12-02
PR: #124 (Draft)
Статус: SOURCE IMPLEMENTED / REGRESSION SOURCE ADDED / EXACT-HEAD CI PENDING / WORKER NOT OPERATIONAL

## Изменение

- MS/TP frame codec теперь принимает source MAC только в диапазоне 0..127.
- Destination MAC допускается только в диапазоне 0..127 либо broadcast 255.
- Зарезервированные значения 128..254 отклоняются отдельно для source и destination.
- Проверка действует и на encode, и на decode; при decode адреса проверяются до передачи кадра в protocol FSM.
- Добавлен отдельный статус INVALID_DESTINATION.
- Regression cases покрывают encode/decode для source=128 и destination=254; тестовый кадр с изменённым MAC пересчитывает header CRC, чтобы проверить именно адресную валидацию, а не CRC rejection.

## Архитектурные границы

- Это pure-C codec validation; UART/RS-485 I/O не добавлен.
- Parser продолжает передавать только полностью декодированные кадры.
- Rust Supervisor остаётся владельцем процесса и Serial Lease.
- Worker не открывает COM/TTY самостоятельно и не пишет telemetry в Supervisor.
- Main entrypoint MS/TP остаётся fail-closed (exit 78) до готовности approved HAL, Supervisor lifecycle и Station Runtime Data Plane.

## Проверки

- Добавлены compiled C regression cases.
- Exact-HEAD Linux/Windows CTest и ASan/UBSan ещё не выполнены; до завершения соответствующих CI jobs тесты не засчитываются как passed.
- Hardware RS-485, timing/fault/soak и end-to-end Supervisor/Data Plane acceptance не заявляются.

## Статус

BACnet MS/TP: codec validation IMPLEMENTED; worker NOT OPERATIONAL / NOT ACCEPTED.
PR #124 остаётся Draft.
