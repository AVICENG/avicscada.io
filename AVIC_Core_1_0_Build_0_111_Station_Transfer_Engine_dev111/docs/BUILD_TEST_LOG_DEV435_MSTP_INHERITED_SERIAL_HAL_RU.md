# DEV435 — BACnet MS/TP: Supervisor-inherited RS-485 HAL

Дата: 2026-12-03

## Что реализовано

- Добавлен `mstp_serial_hal.c/.h` с отдельными POSIX и Windows реализациями.
- Worker принимает только заранее унаследованный дескриптор/handle:
  - Linux: `AVIC_WORKER_SERIAL_FD` (Supervisor child mapping FD 198).
  - Windows: `AVIC_WORKER_SERIAL_HANDLE` (десятичное значение HANDLE из allowlist).
- Worker не открывает COM/TTY по строковому пути и не закрывает родительский lease handle при STOP/cleanup.
- Настройка UART: 8 data bits, no parity, 1 stop bit; поддержаны скорости 9600, 19200, 38400, 57600, 76800 (POSIX — при наличии системного B76800), 115200.
- Добавлены ограниченные read/write операции на монотонном deadline; POSIX использует poll + nonblocking FD, Windows — очередь COM bytes + GetTickCount64.
- Добавлены RTS direction control modes `none`, `active_high`, `active_low` и Linux `kernel_rs485` через TIOCSRS485 с read-back verification; начальное состояние RTS выставляется в receive-idle.
- Windows serial line errors из ClearCommError приводят к I/O error, а не передаются в RX parser как корректные байты.
- В конфигурационном контракте MS/TP удалено поле `serial_port` и path-based validation. COM/TTY endpoint принадлежит Supervisor, не Worker.
- Architecture Gate проверяет inherited-handle env contract, отсутствие serial path в C Worker config и наличие HAL/test файлов.

## Проверки

На CI commit `c42202080000387734b470df4c4c3dc2d8940e87` (serial HAL only):
- Linux C Worker job: 10/10 CTest passed.
- Windows C Worker job: 10/10 CTest passed.
- В обеих ОС отдельный `avic_bacnet_mstp_serial_hal_tests` прошёл.
- Architecture Gate на том же HEAD: PASS.

На HEAD `7726a981f53e92d8843f9332919a52d62685b068` добавлены runtime transport + wire-level PTY test:
- Linux C Worker job: 11/11 CTest passed.
- Windows C Worker job: 11/11 CTest passed.
- Новый `avic_bacnet_mstp_runtime_tests` прошёл на обеих ОС.
- На более позднем HEAD `56c91aaaa7e5dcaeed33940081abcfed47fabcbe` обновлённый Architecture Gate: PASS.

PTY тест Linux проверяет inherited FD 198, передачу байтов в обоих направлениях через полную frame-write операцию, bounded read timeout, отказ на неподдерживаемой скорости, fail-closed для kernel RS-485 на PTY и то, что HAL close не закрывает Supervisor-owned descriptor.
Windows тест проверяет fail-closed поведение при отсутствии inherited HANDLE и запрет kernel_rs485 режима; Windows реальный COM hardware acceptance не выполнен.

Последний подтверждённый кодовый HEAD для runtime transport: `7726a981f53e92d8843f9332919a52d62685b068`. На нём HAL и runtime transport прошли Linux/Windows CTest 11/11; Architecture Gate на более позднем HEAD также PASS.

## Что НЕ заявлено как готовое

- `main.c` BACnet MS/TP остаётся fail-closed stub (exit 78); HAL ещё не подключён к Worker lifecycle.
- Нет полного initialize/configure/start/READY/STOP ACK IPC lifecycle для MS/TP.
- Добавлен связующий TX transport API и его PTY wire-level тест, но полного runtime event loop RX parser → MAC FSM → TX action → RS-485 HAL пока нет.
- Нет BACnet application layer, объектного чтения/записи, Who-Is/I-Am over MS/TP, Station Runtime Data Plane ingress.
- Нет аппаратной приёмки на RS-485 адаптерах/реальной BACnet MS/TP линии.
- Нет измерения межбайтового timing/jitter под нагрузкой и доказательства соответствия всем временным требованиям MS/TP.

## Статус

- Supervisor-owned serial lease handoff: IMPLEMENTED в Rust process host; отдельный HAL adoption: IMPLEMENTED.
- HAL compile + CTest Linux/Windows: TESTED (10/10 на каждом CI runner).
- Worker operational lifecycle: NOT IMPLEMENTED.
- End-to-end BACnet MS/TP: NOT ACCEPTED.

Этот этап закрывает только serial HAL и границу владения COM/TTY. Он не означает готовность BACnet MS/TP драйвера на 100%.
