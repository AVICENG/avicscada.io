# DEV425 — интеграция BACnet MS/TP RX Parser → MAC FSM

## Что реализовано

- Добавлен `mstp_rx_fsm_bridge`: единый bounded receive path содержит RX Parser и MAC FSM.
- При инициализации FSM выполняется штатный переход INITIALIZE → IDLE.
- Каждый полностью декодированный кадр проходит явное сопоставление всех восьми типов кадра между codec enum и FSM enum.
- Для FSM входа адрес источника, адрес назначения и тип кадра берутся только из декодированного кадра; внешние данные не могут подменить эти поля.
- Контекст вызова предоставляет временные показатели, очередь передачи и reply/release inputs. UART timing и TX scheduling остаются ответственностью будущего HAL/worker loop.
- Повреждённые CRC-кадры отбрасываются парсером и не достигают FSM.
- Добавлены счётчики успешных и отклонённых FSM переходов и callback для результата каждого перехода.
- CMake собирает bridge как отдельную библиотеку, подключает её к frame codec/FSM, добавляет CTest и ASan/UBSan instrumentation.

## Регрессии

Новый `avic_bacnet_mstp_rx_fsm_bridge_tests` проверяет:
- инициализацию интегрированного пути;
- приём корректного TOKEN кадра и фактический переход FSM в USE_TOKEN;
- передачу декодированных source/destination в callback;
- отсутствие изменения FSM при повреждённом header CRC;
- безопасный отказ при NULL аргументах.

## Архитектурные границы

Это интеграция RX Parser → MAC FSM, а не готовый MS/TP Worker. Здесь намеренно нет UART/RS-485 HAL, TX frame scheduler/SendFrame, физического контроля turnaround/silence timing, Rust Supervisor Host Control IPC/STOP lifecycle, Rust Serial Lease, Station Runtime Data Plane ingress, BACnet NPDU/APDU service dispatch или hardware acceptance. `main.c` остаётся fail-closed и не объявляет Worker operational.

## Проверка

- Изменения закоммичены в PR #124.
- В рамках этой записи локальный CMake/CTest и Windows/Linux CI ещё не подтверждены; результаты не объявляются passed.
- Следующий gate: exact-HEAD Linux + Windows build/CTest, ASan/UBSan, затем реализация TX action executor/HAL contract без передачи process/serial ownership из Rust Supervisor.
