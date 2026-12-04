# DEV432–DEV433 — восстановление дерева BACnet MS/TP C Worker

Дата: 2026-12-02
PR: #143
Ветка: `work/bacnet-mstp-mac-tx-cycle-dev429`

## DEV432 — восстановление исходников

Сверка показала, что полноценное исходное дерево уже присутствовало в ветке PR #124 `feature/c-native-workers-next-wave-dev353b`, но отсутствовало в ветке PR #143 и в `main`.

В PR #143 перенесены неизменённые Git blobs:
- 15 файлов `src/`: C implementation и public headers для config, frame codec, RX parser, MAC, FSM, RX/FSM bridge, TX action и fail-closed entrypoint;
- 6 отсутствовавших тестов: config, frame, RX parser, MAC, FSM и TX action;
- два уже имевшихся regression test файла сохранены.

Проверка GitHub Contents API после DEV432 подтвердила наличие полного списка файлов, на который ссылается CMakeLists.txt. Перенос выполнен на уровне Git tree/blob, без переписывания содержимого существующих исходников.

## DEV433 — sanitizer coverage

Новый тест `avic_bacnet_mstp_mac_tx_cycle_tests` добавлен в ASan/UBSan compile/link instrumentation при `AVIC_ENABLE_SANITIZERS=ON`. До этого библиотечные цели и большинство тестов уже имели sanitizer flags, но новый тест не был включён.

## Проверки и честный статус

| Проверка | Результат |
|---|---|
| Наличие всех CMake source/header paths | PASS — Git tree verified |
| Наличие всех CTest source paths | PASS — Git tree verified |
| Сохранение двух regression tests PR #143 | PASS — файлы не заменялись |
| CMake configure | NOT RUN |
| Linux build / CTest | PENDING exact-HEAD CI |
| Windows build / CTest | PENDING exact-HEAD CI |
| ASan / UBSan runtime | PENDING exact-HEAD CI |
| UART/RS-485 hardware | NOT RUN |

## Архитектурный статус

- C-only protocol implementation — соблюдается.
- Python protocol fallback — не добавлялся.
- C Worker entrypoint `main.c` намеренно возвращает NOT READY, пока нет approved FSM integration, AVIC RS-485 HAL, Rust Serial Lease, Supervisor lifecycle и Station Runtime Data Plane admission.
- Source tree restoration не означает operational Worker.
- Реальный UART/RS-485, DE/RE control, baud timing, Rust Serial Lease, operational Supervisor lifecycle/STOP integration и Station Runtime ingress остаются обязательными этапами.

**Итог:** исходное дерево восстановлено; сборочная и аппаратная приёмка ещё не подтверждена. PR остаётся Draft.
