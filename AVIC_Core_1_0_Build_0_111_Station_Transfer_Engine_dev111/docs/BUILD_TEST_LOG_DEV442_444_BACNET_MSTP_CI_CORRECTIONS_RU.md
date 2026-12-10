# DEV442–DEV444 — исправления компиляции и регрессии BACnet MS/TP

Дата: 2026-12-03  
PR: #143  
Ветка: `work/bacnet-mstp-mac-tx-cycle-dev429`

## Исходный дефект

На exact HEAD `38936e469e43670719c464e642a7448a13ff87d1` оба CI target (Linux и Windows) завершились ошибкой компиляции:

- `mstp_frame.c`: параметр `destination` не использовался при `-Werror` / MSVC `/WX`.
- `mstp_fsm.c`: лишняя закрывающая скобка в проверке входного frame metadata; MSVC сообщал C2059.

## DEV442 — исправления

- Исправлена скобка в pre-state validation FSM.
- Encoder и decoder теперь отклоняют broadcast destination для всех frame types, кроме `DATA_NOT_EXPECTING_REPLY`.
- Сохранён broadcast для допустимого unconfirmed data frame.
- Добавлены negative cases на encode и decode broadcast TOKEN.

## DEV444 — результаты первой повторной проверки

После DEV442 сборка прошла на Linux и Windows, но CTest выявил два несоответствия:

1. Старый frame test ожидал `INVALID_LENGTH` для TOKEN с broadcast destination; теперь корректный статус — `INVALID_DESTINATION`.
2. FSM test требовал явного отклонения неизвестного enum value 8. Верхняя граница была заменена на exhaustive switch по всем допустимым frame types, включая отдельный default reject.

Исправлены ожидание теста и enum validation.

## Текущая проверка

- DEV442 exact-head CI: BUILD прошёл на Linux и Windows; CTest завершился 9/11 и 2/11 failing checks были исправлены DEV444.
- DEV444 exact-head workflow: запущен повторно, результат ожидается; до завершения не засчитывать тесты как passed.
- Architecture Gate на DEV442: success.
- Hardware UART/RS-485: не выполнялся.
- Worker entrypoint: остаётся fail-closed / NOT OPERATIONAL.
- Rust Serial Lease handoff, DE/RE timing, Supervisor lifecycle и Station Runtime Data Plane ingress: не реализованы/не приняты.

## Статус

- SPECIFIED: frame addressing, FSM enum validity, bounded TX queue.
- IMPLEMENTED: C frame codec, parser, MAC/FSM, RX/FSM bridge, TX action encoder, bounded queue; исправления DEV442/DEV444.
- TESTED: build прошёл на обоих OS в DEV442; два CTest failure выявлены и исправлены, DEV444 CI ожидается.
- ACCEPTED: нет. MS/TP не является operational и не должен запускаться как реальный UART Worker.

Не считать успешную сборку доказательством реального RS-485 обмена.


## DEV445 — точный Linux/Windows CI результат

- Исправлена ошибка самого FSM test fixture: после положительного перехода тест повторно снимал snapshot output до проверки неизвестного enum. Теперь snapshot FSM/output сбрасывается непосредственно перед отрицательным тестом.
- Exact code HEAD: `580d606c967de465039db40e5972900f9bea595e`.
- GitHub Actions run: `47042157200`.
- Linux CMake configure/build: success; CTest: **11/11 passed** под ASan/UBSan.
- Windows CMake configure/build: success; CTest: **11/11 passed**.
- Architecture Gate на DEV442 HEAD: success.

Это подтверждает компиляцию библиотек, unit/regression tests и fail-closed entrypoint. Это НЕ подтверждает работу UART/RS-485: исполняемый entrypoint по-прежнему намеренно отказывает в запуске, пока не реализованы и не приняты HAL, serial-handle handoff, Rust lifecycle и Runtime ingress.
