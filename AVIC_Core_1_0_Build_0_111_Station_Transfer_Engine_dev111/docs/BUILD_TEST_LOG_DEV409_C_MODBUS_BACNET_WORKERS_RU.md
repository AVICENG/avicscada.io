# DEV409 — C Workers: Modbus TCP/RTU + BACnet/IP/MS/TP

Дата: 2026-12-02  
PR: #124 (Draft)

## Архитектурные границы

- Четыре отдельных protocol worker executable: Modbus TCP, Modbus RTU, BACnet/IP, BACnet MS/TP.
- Rust Supervisor остаётся единственным владельцем worker process lifecycle, watchdog, restart, containment и fencing.
- C Worker не запускает и не перезапускает себя.
- STOP ACK не является подтверждением OS process exit. Supervisor обязан дождаться EOF/reap и только после этого освобождать serial lease.
- Modbus RTU и BACnet MS/TP не допускаются в production lifecycle до Rust-owned Serial Lease.
- Worker telemetry должна идти в Station Runtime по отдельному Data Plane, не через Supervisor hot path.
- Write/command capabilities остаются выключенными: только read-only protocol slice, пока Command Engine и ownership/arbitration не допускают запись.

## Modbus TCP и Modbus RTU

**IMPLEMENTED FOUNDATION**
- CMake создаёт отдельные executable targets `avic-modbus-tcp-c-worker` и `avic-modbus-rtu-c-worker`.
- Compile-time fence запрещает собрать один бинарник с нулём или двумя transport profile defines.
- Shared C implementation использует libmodbus, но протокол жёстко ограничен compile-time profile; cross-transport config/read отклоняется.
- Strict config schema, bounded IPC frames, scope/generation/sequence validation, READY/heartbeat, STOP v1 terminal admission fence.
- Read-only Modbus function support; writes отвечают WRITE_DISABLED.
- RTU имеет конфигурационную валидацию baud/parity/data/stop bits, COM canonicalization на Windows и тесты Linux PTY; несколько unit IDs ограничены allowlist.
- C Worker сам не выполняет restart. Process lifecycle и serial ownership должны перейти под Rust Supervisor.

**DEV409 CI**
- Добавлен отдельный workflow `.github/workflows/modbus-c-workers-ci.yml`.
- Он собирает оба бинарника на Ubuntu и Windows UCRT64, экспортирует два отдельных executable paths и запускает `tests/test_c_modbus_worker_dev223.py`.
- Architecture Gate теперь требует этот workflow и проверяет наличие обоих бинарников в CI contract.

**BLOCKED**
- Rust-owned serial lease transaction для RTU ещё не подключён к Host Control lifecycle.
- Direct Worker Data Plane для Modbus ещё не принят на exact-head end-to-end acceptance.
- Hardware soak, unplug/reconnect, Windows physical COM port и Linux PTY fault injection требуют отдельной верификации.
- До завершения этих gates Modbus RTU не объявляется production-ready.

## BACnet/IP

**IMPLEMENTED FOUNDATION**
- Отдельный C executable `avic-bacnet-c-worker`, pinned BACnet Stack dependency, BACnet/IP datalink only.
- Who-Is/I-Am discovery с bounded range/timeout/result count, I-Am source address length checks и detection of duplicate device-instance address conflicts.
- ReadProperty ACK/Error/Abort/Reject/TSM timeout slice с typed application value decoding.
- Strict configure/discovery/read schemas; scope/generation/sequence fencing; READY/heartbeat; STOP v1 terminal fence.
- Writes остаются disabled.
- DEV409 усиливает ReadProperty ACK correlation: теперь ACK принимается только при совпадении source + invoke ID + object type + object instance + property ID + array index. Несовпадающий tuple переводит ответ в malformed/rejected path, значение не публикуется.
- Added C unit cases: exact tuple, wrong object type, wrong object instance, wrong property, wrong array index.
- Callback source pointers are null-guarded; discovery address lengths are bounded before copying/comparing.

**BLOCKED**
- RPM, COV, confirmed subscription lifecycle, segmentation and BBMD/Foreign Device remain outside the implemented slice.
- BACnet/IP worker lifecycle is not yet dynamically owned through Rust Host Control and is not yet admitted to Station Runtime direct Data Plane.
- Hardware/network interoperability and soak remain pending.

## BACnet MS/TP

**FOUNDATION ONLY — NOT OPERATIONAL**
- Separate executable target exists but operational start returns fail-closed exit 78.
- C11 config validator checks serial path, supported baud, master/slave MAC ranges, Max_Master, Max_Info_Frames, fixed 8N1 and RS-485 direction-control enum.
- Config tests cover valid boundaries and malformed values.
- No upstream MS/TP FSM or platform port is bundled until file-level GPL license review is approved.
- No operational token/FSM/APDU service loop, AVIC RS-485 HAL, inherited serial handle contract or Rust serial lease exists yet.
- Do not describe this target as a functioning BACnet MS/TP protocol worker.

## Exact-HEAD validation

Code HEAD after DEV409 source/gate changes: `fd2c6ad6f040350d63f0ef7691bb1b92a80f5b88`. This log commit follows that code HEAD.

Exact-head workflows were triggered:
- Modbus TCP/RTU C Workers CI — Ubuntu + Windows UCRT64;
- BACnet/IP C Worker CI — Ubuntu + Windows;
- BACnet MS/TP foundation CI — Ubuntu + Windows;
- Architecture Gate;
- Rust Supervisor CI and Worker Data Plane SDK CI.

At the time of recording, jobs are queued/pending. No PASS is claimed. Local native compilation was not run in this session. CI results must be checked against the final PR HEAD after this document commit.

## Readiness statement

- Modbus TCP: C protocol slice implemented; exact-head CI and Rust lifecycle/Data Plane/hardware gates pending.
- Modbus RTU: C protocol slice implemented; Rust-owned serial lease and physical transport gates pending.
- BACnet/IP: discovery + ReadProperty read-only slice implemented; exact-head CI and Rust lifecycle/Data Plane/hardware gates pending.
- BACnet MS/TP: configuration foundation only; operational protocol implementation blocked by approved FSM/license and AVIC HAL/lease design.

PR #124 remains Draft. None of the four workers is marked production-ready by this DEV log.

## DEV441 — Modbus TCP/RTU legacy shutdown bypass закрыт

Дата: 2026-12-02

Source audit четырёх приоритетных C Workers показал, что общий Modbus C executable (из которого собираются отдельные TCP и RTU профили) всё ещё принимал kind=shutdown, закрывал libmodbus transport и завершался без STOP v1 ACK. Это позволяло обойти обязательную correlated STOP/ACK семантику Rust Supervisor.

Исправление:
- legacy shutdown теперь отвечает error / STOP_ACK_REQUIRED и не закрывает transport, не устанавливает stopping fence и не завершает процесс;
- отдельные Modbus TCP и Modbus RTU бинарники наследуют исправление из общего C source, сохраняя раздельные compile-time transport profiles;
- compiled-worker cross-transport regression заменена проверкой legacy shutdown rejection, живого процесса после rejection, точного STOP v1 correlation + attempt ID, ожидания stdin EOF и только затем exit 0.

Тестовый сценарий выполняется для обоих executable профилей. Exact-head Linux/Windows UCRT64 build, ASan/UBSan и pytest jobs после DEV441 ещё не подтверждены. Не заявлять PASS до завершения CI.


## DEV442 — удалён legacy exit-after lifecycle путь

После DEV440/DEV441 удалены неиспользуемые параметры exit_after/quit и ветвления выхода по legacy shutdown из main loop обоих C Worker implementations. Теперь process exit происходит только при закрытии Supervisor-owned IPC stdin (EOF) либо при fail-closed IPC/transport error. Это устраняет оставшийся технический артефакт старого способа завершения и сохраняет STOP v1 ACK → stdin EOF → process exit.

Статус: source обновлён и прочитан обратно; C compiler / pytest / Linux+Windows exact-head CI после DEV442 ещё не подтверждены.


## DEV443 — BACnet MS/TP bounded IPC framing и STOP/EOF lifecycle

Дата: 2026-12-03

Добавлен C IPC framing слой для Driver SDK v1:
- 4-byte unsigned big-endian length + UTF-8 JSON object;
- incremental accumulator принимает частичные header/body и несколько кадров за один feed;
- предел 1 MiB проверяется до allocation;
- нулевая/превышенная длина, некорректный JSON/UTF-8, duplicate JSON keys и truncated EOF отклоняются fail-closed;
- после framing/callback error parser poisoned: повторная синхронизация потока запрещена;
- encoder формирует тот же wire format.

Уточнён lifecycle сессии:
- stop_prepare завершает event loop и закрывает только Worker-копию inherited serial handle, переводя состояние в STOPPING;
- только после успешной записи полного stop_ack вызывается stop_ack_sent и состояние становится WAIT_SUPERVISOR_EOF;
- только clean EOF на Supervisor→Worker IPC переводит сессию в STOPPED;
- EOF timeout переводит сессию в FAILED;
- повторный ACK и runtime step после STOP отвергаются.

Тесты добавлены для fragmented header/body, concatenated frames, big-endian encoding, zero/oversized length, truncated header/body, invalid JSON, callback failure и STOP/ACK/EOF state transitions.

**Exact HEAD:** `09cca676a631046d05b1d87c20a3aac7b804dcde`.
- BACnet MS/TP C Worker CI — Ubuntu: build PASS, CTest 15/15 PASS.
- Architecture Gate: PASS.
- Windows UCRT64 job: ещё выполняется; PASS не заявляется до завершения.
- AVIC Core CI: pending.
- `src/main.c` остаётся fail-closed: framer и lifecycle state machine ещё не подключены к реальному IPC transport/event multiplexer. Нет Linux poll integration, Windows pipe-reader/overlapped transport, ACK write/flush integration, bounded EOF wait или Rust Supervisor→C Worker end-to-end acceptance. Поэтому этот этап не делает MS/TP worker operational/production-ready и не повышает readiness до завершения интеграции и exact-head cross-platform CI.


## DEV444–DEV445 — Worker serial-handle close и event mux foundation

Дата: 2026-12-03

DEV444:
- Исправлен `avic_mstp_serial_close()`: закрывает унаследованную Worker-копию FD через `close()` на POSIX и HANDLE через `CloseHandle()` на Windows.
- Rust Supervisor сохраняет собственную копию дескриптора и serial lease до OS process reap.
- PTY lifecycle test проверяет одновременно: Worker FD 198 уже закрыт, исходный Supervisor-side FD остаётся открытым.
- Это исправляет прежнее расхождение: старый HAL только обнулял поле serial и фактически не закрывал Worker-дескриптор.

DEV445:
- Добавлен `mstp_event_mux`: Linux backend ждёт IPC и serial FD одним `poll()`, возвращает раздельные флаги IPC readable/EOF, serial readable/error; timeout ограничивается ближайшим FSM или EOF absolute deadline.
- Windows backend ждёт IPC wakeup event и serial OVERLAPPED event через `WaitForMultipleObjects`. Владение reader thread, создание/сброс событий и overlapped serial operation остаются за транспортным интегратором.
- Добавлен PTY + pipe test на одновременную готовность IPC и serial.

**Текущий статус:** модуль ожидания пока не подключён к `main.c` и существующий MS/TP event loop всё ещё сам читает serial через HAL. Windows reader thread / OVERLAPPED setup ещё не реализованы. Нет обработки STOP в основном цикле, приоритета STOP над serial RX в одном тике, ACK write/flush и EOF deadline transport integration. `main.c` остаётся fail-closed. Готовность MS/TP не повышается.

**Exact HEAD:** `a67f4989d6e3ec74727930e1840023cf376a0304`.
- BACnet MS/TP C Worker CI: queued.
- Architecture Gate: queued.
- AVIC Core CI: pending.
- Ни один из этих прогонов пока не объявляется PASS на этом HEAD.


## DEV446–DEV448 — внешний неблокирующий RX/Timer API для MS/TP

Дата: 2026-12-03

DEV446:
- В mstp_event_loop.h объявлен внешний API avic_mstp_event_loop_on_serial_rx(), avic_mstp_event_loop_on_timer_tick() и avic_mstp_event_loop_next_deadline_ms().
- Контракт явно требует от вызывающего цикла сначала обслуживать IPC/STOP и только затем передавать serial bytes в RX обработчик.
- Время задаётся вызывающим циклом в monotonic milliseconds, совместимых с event mux.

DEV447:
- Реализован прямой неблокирующий RX feed: обработчик получает байты от внешнего мультиплексора, прогоняет parser → FSM → TX и не вызывает serial read/wait.
- Реализован отдельный Timer Tick: inter-octet timeout, FSM transition и действие TX обрабатываются без ожидания UART.
- Добавлен расчёт ближайшего дедлайна для частичного кадра и MAC no-token timeout.
- Старый avic_mstp_event_loop_step() пока сохранён для совместимости; управляющий main.c ещё не переведён на внешний API.

DEV448:
- Расширен PTY event-loop test: проверяется прямой RX feed, автоматический Reply-To-Poll TX, доступность дедлайна и запрет RX/Timer Tick после запроса STOP.
- Эти тесты ещё должны пройти exact-head Linux/Windows CI; локальный компилятор и CI PASS в рамках этого изменения не заявляются.

**Текущий статус:** новый API подготовил основу для единого внешнего цикла, но main.c всё ещё fail-closed. IPC framing/STOP dispatch, приоритет IPC над Serial, отключение serial wait-set после STOP, stop_ack write/flush, EOF deadline и Windows IPC reader thread/bounded queue ещё не интегрированы. Готовность BACnet MS/TP не повышается.


## DEV450–DEV452 — IPC-only wait set после STOP и regression

DEV450:
- event mux теперь допускает отключённый serial endpoint: POSIX serial_fd = -1, Windows serial OVERLAPPED event = NULL.
- В этом режиме мультиплексор продолжает ждать IPC и абсолютный EOF/FSM deadline; закрытый COM не должен оставаться в wait set.

DEV451–DEV452:
- Добавлен тест перехода с одновременного IPC+Serial wait на IPC-only wait set.
- Исправлен сам regression test: после readiness проверки он теперь потребляет байты из pipe/PTy, иначе повторный poll корректно возвращал бы прежнюю готовность вместо ожидаемого timeout.

**Ограничение:** main.c ещё не передаёт отключённый serial endpoint после STOP, поскольку управляющий IPC lifecycle пока не интегрирован. Windows reader thread/bounded queue и реальный EOF state также отсутствуют. Все новые тесты ожидают exact-head CI; PASS не заявляется.


## DEV454–DEV458 — точные дедлайны внешнего MS/TP scheduler

DEV454:
- В event-loop state добавлены monotonic timestamps входа в MAC state и текущего события. Это устраняет зависимость внешнего scheduler от внутренних чтений COM и позволяет вычислять дедлайн относительно конкретного перехода FSM.

DEV455–DEV456:
- next_deadline_ms() переведён с одного общего no-token таймера на state-specific deadlines: IDLE/no-token, WAIT_FOR_REPLY, PASS_TOKEN, NO_TOKEN recovery slot, POLL_FOR_MASTER, ANSWER_DATA_REQUEST, а также немедленный tick для USE_TOKEN/DONE_WITH_TOKEN.
- Timer Tick получает время вызывающего event mux; callback RX использует переданный timestamp, а не читает часы независимо.

DEV457:
- Исправлена совместимость legacy event_loop_step(): его RX callback также получает реальное monotonic время текущего чтения, а не старое время инициализации.

DEV458:
- Добавлен тест точной последовательности: IDLE deadline 1500 ms, до deadline FSM остаётся IDLE, в deadline переходит в NO_TOKEN, следующий recovery deadline становится 1550 ms.

**Ограничения:** main.c всё ещё fail-closed. Новый scheduler не подключён к IPC framing/mux; STOP dispatch, ACK/EOF и Windows reader thread пока не реализованы. CI для exact HEAD ожидается; готовность драйвера не повышается.


## DEV460–DEV468 — bounded IPC queue и Windows stdin reader

DEV460–DEV464:
- Добавлена потокобезопасная очередь IPC JSON frames с жёсткими пределами: максимум 8 сообщений и суммарно 1 MiB.
- Producer блокируется на condition variable при исчерпании лимита; после освобождения места получает wakeup. При закрытии очереди ожидающий producer разблокируется и отклоняет новые кадры.
- Очередь сохраняет close status: clean EOF отдельно от transport/framing error. Windows использует manual-reset wakeup event; reset выполняется под тем же lock, что и изменение очереди, чтобы не потерять сигнал между producer и consumer.
- Добавлены тесты FIFO, capacity, drain, отказа enqueue после close и различения EOF/error.

DEV465–DEV468:
- Добавлен Windows IPC stdin reader thread: синхронный ReadFile выполняется в отдельном потоке, framing — тем же строгим incremental framer, кадры помещаются в bounded queue.
- При заполнении очереди reader блокируется внутри queue_push; следовательно, он перестаёт читать stdin и backpressure доходит до Supervisor pipe, без unbounded memory growth.
- ERROR_BROKEN_PIPE/EOF принимаются как чистое закрытие только если framer находится на границе кадра; обрезанный кадр и ошибки чтения закрывают очередь с ненулевым кодом.
- Reader сигнализирует wakeup event и имеет join/destroy API. Добавлен Windows pipe test: framed hello → EOF → drain → clean close status. На POSIX добавлен явный platform-guard test.

**Ограничения:** Windows reader/queue пока не подключены к main.c и не прошли exact-head Windows CI. Main остаётся fail-closed; Supervisor handshake, `initialize/configure/start`, Runtime admission и STOP/ACK/EOF orchestration ещё не интегрированы. Не считать этот этап сквозным Worker и не повышать готовность BACnet MS/TP.


## DEV470–DEV480 — MS/TP IPC lifecycle bridge: initialize/configure/start

Добавлен первый проверяемый слой lifecycle bridge поверх DEV437–DEV468:

- `avic_mstp_ipc_accept_configure()` принимает только `configure` с точным следующим входящим sequence (`2` после `initialize`), совпадающими WorkerScope и Generation.
- Payload конфигурации имеет закрытый набор полей: `protocol=bacnet-mstp`, `baud_rate`, `node_role`, `station_mac`, `remote_station_mac`, `max_master`, `max_info_frames`, `data_bits=8`, `stop_bits=1`, `parity=N`, `direction_control`, `inter_octet_timeout_ms`, `tx_timeout_ms`.
- Все числовые поля проверяются до преобразования; конфигурация проходит `avic_mstp_config_validate()`. Некорректный профиль не меняет входящий sequence.
- `avic_mstp_ipc_accept_start()` принимает пустой payload `start` только с sequence `3`, после успешно принятого `configure`.
- `avic_mstp_ipc_build_response()` формирует correlated response с отдельным исходящим sequence, точным WorkerScope/Generation и копией payload. Это позволяет отправить `ready`, `configured`, затем `status` без смешения входящей и исходящей последовательностей.
- CTest `avic_bacnet_mstp_ipc_lifecycle_tests`: проверяет initialize→ready correlation, configure→start sequence, отказ start до configure, чужой scope, нарушение 8N1 и fail-closed при невалидном унаследованном serial endpoint на Linux/Windows.
- `avic_bacnet_mstp_ipc_stop` теперь явно линкуется с config validator; новый lifecycle CTest зарегистрирован и включён в sanitizer target.

**Граница готовности:** это Step 1 bridge и его unit tests, а не подключённый production `main.c`. `main.c` всё ещё fail-closed; реальный Rust Supervisor пока не подтверждён как источник именно этого MS/TP configure payload. До интеграции обеих сторон, общего Mux Loop, STOP/ACK/EOF и Station Runtime Data Plane admission нельзя снимать `exit 78` и нельзя повышать readiness MS/TP. Результаты CI фиксируются только для exact HEAD после завершения workflow.


## DEV485 — executable linkage for MS/TP lifecycle modules

В `CMakeLists.txt` executable `avic-bacnet-mstp-c-worker` больше не линкуется только с `avic_bacnet_mstp_config`. Подключены реальные static targets:

- `avic_bacnet_mstp_worker_session` (транзитивно config, serial HAL, event loop, runtime, RX/FSM/TX и frame codec);
- `avic_bacnet_mstp_event_mux`;
- `avic_bacnet_mstp_ipc_stop` (framing + JSON/Jansson + UUID);
- `avic_bacnet_mstp_ipc_queue`;
- `avic_bacnet_mstp_ipc_reader` (Windows reader implementation и POSIX fail-closed stub).

Это устраняет известную неполноту link graph и подготавливает executable к использованию lifecycle API без дублирования реализации. **Это не снимает заглушку `main.c` и не означает, что lifecycle уже исполняется.** Проверка линковки Linux/Windows должна быть подтверждена CI на exact HEAD.

### Открытые интеграционные блокеры перед включением production loop

1. `avic_mstp_worker_configure()` сам вызывает `avic_mstp_serial_open()` по `AVIC_WORKER_SERIAL_FD` / `AVIC_WORKER_SERIAL_HANDLE`; после configure mux должен получить именно принятый session endpoint, а не независимо открывать или повторно закрывать его.
2. POSIX mux принимает stdin FD и serial FD. Windows mux ждёт IPC wakeup event и OVERLAPPED serial event, но текущий Windows serial HAL использует синхронный `ReadFile`; нужен настоящий overlapped serial RX path или отдельный bounded RX reader с тем же IPC-first arbitration. Подмена event фиктивным сигналом запрещена.
3. Registry хранит `initial_config` и доверенный `WorkerIdentity`, включая точный capability set. В репозитории нет подтверждённого зарегистрированного профиля именно для `bacnet-mstp`; нельзя зашивать произвольные capabilities в `ready`.
4. Нужно подтвердить, что Rust Supervisor фактически отправляет JSON IPC v1 `initialize/configure/start` с тем же MS/TP configure schema. Одного наличия JSON envelope validator и generic worker registry недостаточно.
5. До `status(RUNNING)` и разрешения serial polling требуется проверенный Data Plane admission. `ready`/`configured` сами по себе не доказывают admission.
