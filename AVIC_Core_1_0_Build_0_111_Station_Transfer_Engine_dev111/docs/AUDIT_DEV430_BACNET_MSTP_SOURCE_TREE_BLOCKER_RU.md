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
