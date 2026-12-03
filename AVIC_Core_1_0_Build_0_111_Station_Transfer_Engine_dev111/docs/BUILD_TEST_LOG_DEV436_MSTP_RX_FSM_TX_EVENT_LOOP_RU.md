# DEV436 — BACnet MS/TP: RX → MAC FSM → TX event loop

Дата: 2026-12-03

## Что реализовано

Добавлен модуль `mstp_event_loop.c/.h`, связывающий уже существующие RX parser, RX/FSM bridge, MAC FSM, TX action encoder и inherited RS-485 HAL.

- Event loop принимает только уже открытый Supervisor-inherited serial endpoint; самостоятельно не открывает COM/TTY и не закрывает OS handle.
- Один bounded iteration выполняет serial RX, обработку межбайтового тайм-аута, передачу полных кадров в RX/FSM bridge и одну timer-driven FSM transition.
- RX выполняется по одному байту на HAL read, чтобы не терять паузу между последовательными чтениями внутри одного большого буферизованного read.
- Временные измерения event loop используют монотонные часы: `CLOCK_MONOTONIC` на POSIX и `GetTickCount64` на Windows.
- Проверенные control actions отправляются через существующий TX encoder и полную RS-485 frame-write операцию.
- Реализована автоматическая цепочка control plane MAC: получение Token → завершение локальной передачи при пустой очереди → Poll For Master → Reply To Poll → передача Token найденному следующему master.
- CRC/header/data ошибки и истечение межбайтового тайм-аута не передаются в FSM как валидные кадры; они учитываются как invalid-frame события.
- Добавлен cooperative `request_stop` API. Он останавливает последующие итерации event loop, не закрывая Supervisor-owned descriptor.
- Payload-bearing действия `SEND_REPLY` и `SEND_QUEUED_FRAME` fail closed с отдельным статусом: BACnet NPDU/APDU не генерируется и не подменяется фиктивными данными.

## Проверки exact HEAD

Кодовый HEAD: `868815ddc44f0cec6bd7125412363661a9f75d9e`.

GitHub Actions:
- BACnet MS/TP C Worker CI: run `47067083546`.
- Linux: Configure PASS, Build PASS, CTest **12/12 PASS**.
- Windows: Configure PASS, Build PASS, CTest **12/12 PASS**.
- Architecture Gate: run `47067083424`, PASS на том же HEAD.

Новый тест `avic_bacnet_mstp_event_loop_tests`:
- Linux PTY: валидный Poll For Master проходит RX parser → MAC FSM → автоматический Reply To Poll wire frame.
- Linux PTY: получение Token переводит FSM в DONE_WITH_TOKEN; пустая очередь приводит к Poll For Master.
- Linux PTY: валидный Reply To Poll приводит к автоматической отправке Token следующему master.
- Linux PTY: неполный кадр прерывается по межбайтовому тайм-ауту и не вызывает frame callback.
- Linux PTY: cooperative STOP прекращает дальнейшие итерации; inherited FD остаётся открытым после finish/close HAL.
- Windows: отдельная fail-closed проверка некорректного/неподготовленного serial endpoint; реальный COM hardware не тестировался.

В ходе расширения сценария Token CI выявил устаревшее ожидаемое значение callback counter в тесте. Исправлен тестовый assertion; итоговый exact-head прогон на Linux и Windows зелёный.

## Ограничения — не считать закрытыми

- `main.c` по-прежнему fail-closed; event loop пока не подключён к production worker process lifecycle.
- Rust Supervisor IPC STOP v1, correlated `stop_ack`, EOF и подтверждение OS process reap не подключены к этому event loop. Cooperative stop API — только внутренняя точка интеграции, не доказательство завершённого STOP lifecycle.
- Нет полной обработки BACnet application NPDU/APDU, ReadProperty/WriteProperty, Test Request payload response, queued application traffic и discovery I-Am/Who-Is.
- Payload-bearing FSM actions намеренно возвращают APPLICATION_PAYLOAD_REQUIRED до подключения application service/queue.
- Нет подключения к authenticated C Data Plane SDK и Station Runtime ingress.
- Linux PTY тест не заменяет физический RS-485 адаптер. Windows CI проверяет сборку и fail-closed ветку, а не передачу по реальному COM.
- Монотонные timestamps фиксируются на границах последовательных HAL read; аппаратная timestamping каждого UART character и нагрузочное измерение jitter ещё не выполнены.
- Не проведены hardware acceptance, multi-node bus soak, шум/обрыв/коллизии на реальной линии и fault injection процесса Supervisor.

## Статус этапа

- RX parser → MAC FSM → TX control-frame event loop: IMPLEMENTED.
- Linux/Windows compile + CTest: TESTED, 12/12 на каждой ОС на exact HEAD.
- Architecture Gate: PASS на exact HEAD.
- Rust Supervisor STOP/ACK + OS reap: NOT INTEGRATED.
- BACnet application layer + Station Runtime Data Plane: NOT IMPLEMENTED.
- Полноценный BACnet MS/TP driver / production acceptance: NOT ACCEPTED.

Этот этап подтверждает только тестируемый control-frame event loop. Он не означает готовность MS/TP драйвера к эксплуатации на объекте и не повышает готовность BACnet/IP или Modbus TCP.
