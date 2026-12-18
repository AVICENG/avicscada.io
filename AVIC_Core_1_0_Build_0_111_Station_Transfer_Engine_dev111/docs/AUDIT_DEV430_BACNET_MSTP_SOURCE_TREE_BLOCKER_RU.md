# DEV430 — аудит исходного дерева BACnet MS/TP C Worker

Дата: 2026-12-02

## Проверенная ветка

- Branch: `work/bacnet-mstp-mac-tx-cycle-dev429`
- HEAD до этого аудита: `767749c265d4b712c6100b5c77cd4fd4159c3a15`
- PR: #143

## Фактическое содержимое каталога

Проверен GitHub Contents API для:

`native-workers/bacnet-mstp-c-worker/`

В каталоге присутствуют только:
- `CMakeLists.txt`
- `tests/`

В `tests/` присутствуют только:
- `test_mstp_mac_tx_cycle.c`
- `test_mstp_rx_fsm_bridge.c`

Каталог `src/` отсутствует. Поэтому CMake ссылается на отсутствующие исходники:
- `src/mstp_config.c`
- `src/mstp_frame.c`
- `src/mstp_rx_parser.c`
- `src/mstp_mac.c`
- `src/mstp_fsm.c`
- `src/mstp_rx_fsm_bridge.c`
- `src/mstp_tx_action.c`
- `src/main.c`

Заголовки, необходимые тестам и библиотекам (`mstp_fsm.h`, `mstp_tx_action.h`, `mstp_frame.h` и др.), в этом каталоге также отсутствуют.

## Вывод

1. Нельзя подтвердить компиляцию или запуск нового regression test.
2. Нельзя считать текущий каталог полноценным C Worker implementation.
3. Текущий CMake target не может быть принят как сборочно подтверждённый на этом дереве.
4. BACnet MS/TP Worker остаётся NOT OPERATIONAL / NOT ACCEPTED.
5. Нельзя добавлять фиктивный Python fallback или объявлять RS-485 readiness.

## Следующий обязательный этап

Восстановить в этом каталоге согласованный C source tree и публичные headers, затем:
- привести API FSM/TX к одному контракту;
- обеспечить полную связь frame parser → RX/FSM → MAC scheduler → TX encoder;
- добавить bounded TX queue и проверяемые состояния/таймауты;
- реализовать HAL для реального UART/RS-485 с DE/RE и baud timing;
- получить Rust-owned Serial Lease и Supervisor lifecycle/STOP v1;
- подключить telemetry ingress к Station Runtime;
- выполнить Linux + Windows exact-HEAD build/CTest, sanitizers и аппаратную RS-485 приёмку.

До прохождения этих этапов тесты и Worker не имеют статуса ACCEPTED.


## Дополнительная проверка CTest source list (DEV431)

Повторно сверены все пути из секции `BUILD_TESTING` в фактическом `CMakeLists.txt` с содержимым `tests/`. В каталоге присутствуют только два файла:
- `tests/test_mstp_mac_tx_cycle.c`
- `tests/test_mstp_rx_fsm_bridge.c`

При этом CMake дополнительно ссылается на отсутствующие тестовые исходники:
- `tests/test_mstp_config.c`
- `tests/test_mstp_frame.c`
- `tests/test_mstp_rx_parser.c`
- `tests/test_mstp_mac.c`
- `tests/test_mstp_fsm.c`
- `tests/test_mstp_tx_action.c`

Таким образом, проблема шире отсутствующего `src/`: текущая конфигурация CMake также не может сформировать заявленные test targets. Наличие двух regression-файлов не компенсирует отсутствующие production headers, library sources и остальные тесты. Исполнение CMake/CTest в этой среде не заявляется; вывод основан на сверке путей CMake с фактическим деревом GitHub.

## Уточнённый блокирующий критерий

До снятия блокера должны существовать и быть проверены **все** source/header/test paths, перечисленные в CMake. Запрещено временно удалять targets из CMake только ради зелёной конфигурации: это скроет отсутствующую реализацию и уменьшит регрессионное покрытие. После восстановления дерева требуется clean configure/build/CTest на Linux и Windows exact HEAD, затем ASan/UBSan и аппаратная RS-485 приёмка.


## DEV432 — результат последующей сверки и исправление

Дата: 2026-12-02

Вывод DEV430/DEV431 был корректен только для проверенной ветки PR #143 на тот момент. Дополнительная сверка обнаружила, что полный C source/header/test tree уже существовал в ветке PR #124: `feature/c-native-workers-next-wave-dev353b`. Поэтому исходники не требовалось писать с нуля.

В DEV432 в ветку PR #143 перенесены неизменённые Git blobs из этой ветки:
- 15 файлов `src/` (C sources и headers, включая fail-closed `main.c`);
- 6 отсутствовавших unit-test файлов;
- существующие в PR #143 regression tests сохранены без замены.

После переноса в каталоге присутствуют все production source/header paths и все test source paths, на которые ссылается CMakeLists.txt. Само наличие файлов не означает, что код скомпилирован или что Worker operational.

DEV433 дополнительно включает новый MAC→TX regression test в ASan/UBSan instrumentation. Точный HEAD после DEV433 и результаты Linux/Windows CI должны быть зафиксированы отдельно после завершения workflow.

**Статус после DEV432/DEV433:**
- source-tree completeness: RESTORED (Git tree verified);
- CMake configure/build/CTest: NOT YET VERIFIED on exact HEAD;
- FSM/frame/MAC/TX libraries: IMPLEMENTATION PRESENT, acceptance pending;
- Worker process entrypoint: deliberately FAIL-CLOSED / NOT READY;
- UART/RS-485 HAL, DE/RE and real serial timing: NOT IMPLEMENTED;
- Rust-owned Serial Lease, Supervisor operational lifecycle and Station Runtime Data Plane ingress: NOT IMPLEMENTED / NOT ACCEPTED;
- physical RS-485 acceptance: NOT PERFORMED.

Нельзя повышать статус до OPERATIONAL только по восстановлению исходников или успешной компиляции библиотек.

## DEV434/DEV436 — корреляция подтверждённого ответа

После восстановления исходного дерева выполнена дополнительная проверка FSM.

Найдено: состояние WAIT_FOR_REPLY принимало любой reply-type кадр, адресованный локальному MAC, не проверяя адрес отправителя и тип ответа, ожидаемый для исходного запроса.

Исправление:
- сохраняется ожидаемый source MAC unicast destination;
- DATA_EXPECTING_REPLY принимает DATA_NOT_EXPECTING_REPLY или REPLY_POSTPONED от ожидаемого MAC;
- TEST_REQUEST принимает TEST_RESPONSE или REPLY_POSTPONED от ожидаемого MAC;
- неверный source или неверный reply type не доставляется как подтверждённый ответ и переводит FSM в fail-safe DROP_TOKEN.

Добавлены отрицательные regression cases на чужой source MAC и неверный reply type от правильного MAC. Положительный сценарий ответа от ожидаемого MAC сохранён.

## DEV435 — сборочный gate

Добавлен `.github/workflows/bacnet-mstp-c-worker.yml` с Linux/Windows CMake build + CTest и Linux ASan/UBSan. Для активации workflow он вынесен отдельным инфраструктурным PR #144, поскольку новый workflow из PR #143 не запускается GitHub до появления файла на base branch.

На момент этой записи exact-head CMake/CTest для DEV434/DEV436 НЕ ЗАПУЩЕНЫ и НЕ ПОДТВЕРЖДЕНЫ. PR #143 остаётся Draft. UART/RS-485, Serial Lease, Supervisor lifecycle и Runtime ingress остаются отдельными незакрытыми этапами.
