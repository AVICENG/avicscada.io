# DEV409 — OS-handle Serial Lease foundation

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: IMPLEMENTED FOUNDATION / NOT INTEGRATED INTO SUPERVISOR / CI PENDING

## Цель

Убрать ложную модель, в которой Serial Lease мог бы быть представлен только строкой endpoint или lock-file. Эксклюзивное владение COM/TTY должно подтверждаться удерживаемым OS handle.

## Реализовано

Добавлен модуль rust/avic-system-runtime/src/serial_lease.rs и экспортирован из lib.rs.

- Lease содержит Supervisor-assigned owner ID, нормализованный endpoint key и открытый OS File handle.
- Linux/Unix backend разрешает alias через canonicalize, открывает resolved endpoint с O_NOCTTY, O_CLOEXEC, O_NONBLOCK и O_NOFOLLOW, проверяет character-device и устанавливает TIOCEXCL.
- Windows backend нормализует COMn и \\.\COMn к единому ключу и открывает устройство с share_mode(0), удерживая exclusive handle.
- Валидация owner и endpoint ограничена по длине и отклоняет control characters.
- Unit tests покрывают malformed owner/endpoint, regular-file rejection на Unix и COM normalization на Windows.

## Критические ограничения

Это только OS-handle foundation. Он намеренно НЕ подключён к WorkerSupervisor::start/stop:

- HostControlRuntime пока не хранит lease в lifecycle record.
- Lease не переживает рестарт Host как доказательство владения; startup recovery и process/handle reconciliation не реализованы.
- Нет доказанной защиты от Linux device-node replacement/TOCTOU во всех mount namespace сценариях.
- Нет Windows device identity / SetupAPI verification и hardware alias reconciliation.
- Нет подтверждённого освобождения lease только после STOP ACK + EOF drain + bounded reap + handle cleanup.
- Quarantined ownership пока не привязана к этому объекту.

Следовательно, Modbus RTU и BACnet MS/TP не получают production serial ownership и остаются NOT ACCEPTED.

## Следующий обязательный шаг DEV410

1. Добавить lease slot в Host-owned managed DriverInstance record.
2. Захватывать lease до spawn; при partial spawn failure передавать lease в Quarantined ownership.
3. Удерживать lease в STARTING/RUNNING/STOPPING/QUARANTINED.
4. Освобождать только после подтверждённого reap и очистки всех Worker handles.
5. Fault injection: busy port, duplicate endpoint aliases, partial spawn, lost ACK, exit-before-ACK, containment failure, reap timeout, Host restart.
6. Exact-HEAD Linux + Windows CI и physical RS-485 acceptance.

DEV409 не меняет C Worker protocol и не объявляет ни один из четырёх драйверов production-ready.



## DEV443 — критическая проверка handoff serial handle до интеграции lease

Дата: 2026-12-02

Source audit выявил конфликт между текущей реализацией SerialLease и тем, как Modbus RTU C Worker открывает порт:

- Linux SerialLease открывает tty с O_NOCTTY | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW, затем включает TIOCEXCL.
- Windows SerialLease открывает COM с share_mode(0), то есть эксклюзивным CreateFile доступом.
- Modbus RTU Worker независимо вызывает modbus_new_rtu(path, ...) и libmodbus открывает тот же путь повторно внутри modbus_connect().

Если Supervisor начнёт удерживать текущий SerialLease перед запуском такого Worker, второе открытие того же tty/COM может быть запрещено самим lease. Следовательно, текущий lease нельзя просто подключить перед spawn и считать работоспособным: он способен заблокировать открытие порта самим C Worker.

Обязательное решение до production wiring:
1. Supervisor открывает и удерживает единственный serial handle.
2. Тот же OS handle безопасно передаётся конкретному C Worker (Linux inherited/duplicated FD с контролем CLOEXEC; Windows DuplicateHandle/explicit inheritable handle с проверкой process identity).
3. C Worker конфигурирует baud/parity/data/stop bits и RTS/DE/RE на переданном handle, не открывая endpoint path повторно.
4. STOP v1 закрывает Worker-side duplicate; Supervisor освобождает исходный lease только после подтверждённого process reap.
5. Fault tests доказывают, что второй AVIC Host не может получить lease, а Worker-владелец успешно выполняет реальный RTU обмен на переданном handle.

До этого изменения не включать текущий TIOCEXCL/share_mode(0) lease в Modbus RTU spawn path. Не ослаблять эксклюзивность до advisory-only lock ради обхода проблемы.

Статус: BLOCKER / source audit. Передача FD/HANDLE в C Worker и Linux/Windows acceptance ещё не реализованы.


## DEV446 — OS-level regression test для эксклюзивного TTY lease

Дата: 2026-12-03

- В `serial_lease.rs` добавлен Linux PTY test: создаётся master/slave pseudo-terminal, Supervisor получает `SerialLease` на slave, затем второй независимый open того же slave должен завершиться ошибкой при удерживаемом lease.
- Тест проверяет не только валидацию пути/типа файла, но и фактическое действие `TIOCEXCL` на уровне ядра.
- Commit: `0238b7f1a570d051f7d85e15d02611f5bd1efbe3`.
- Exact-HEAD CI для этого коммита пока не найден; тест не засчитывается как passed до Linux CI.
- Windows parity остаётся отдельным обязательным acceptance: exclusive COM open, alias identity и конкурирующий CreateFile.
- Это тестирует только lease primitive. DEV443 handoff blocker остаётся: C Worker ещё не использует переданный Rust handle и не должен запускаться с текущим lease wiring.

## DEV447 — проверка освобождения эксклюзивного PTY lease

- Расширен Linux PTY regression test: после подтверждения, что второй независимый open блокируется активным `TIOCEXCL` lease, тест явно уничтожает последний объект `SerialLease` и повторно открывает тот же PTY.
- Ожидаемая семантика: эксклюзивность удерживается на протяжении жизни Supervisor handle и снимается только после его закрытия.
- Это проверяет kernel-level acquire/release, но **не** передачу FD дочернему Worker, не доказательство общего open file description, не STOP/reap/quarantine и не Windows COM handoff.
- Изменение закоммичено: `92af131eb58285619b1918622ae022898f0b17bd`.
- Exact-head CI для DEV447 ещё не подтверждён; тест не засчитывается как passed.
- Serial handle handoff остаётся BLOCKER для интеграции Modbus RTU и BACnet MS/TP.

## DEV448–450 — Unix serial descriptor handoff и владение lease в Supervisor

**Реализовано в Rust:**
- `WorkerProcess::spawn_with_serial_handle()` добавляет Linux/Unix handoff уже открытого Supervisor FD в фиксированный дочерний descriptor `198`, объявленный через `AVIC_WORKER_SERIAL_FD=198`.
- Child-side hook использует только `dup2` и `fcntl`; исходный родительский descriptor остаётся `FD_CLOEXEC`. Обычный `spawn()` не меняет поведение и не наследует serial handle.
- `SerialLease::worker_handle()` предоставляет только borrowed handle; право владения и срок жизни остаются у Rust Supervisor.
- `WorkerSupervisor::start_with_serial_endpoint()` получает эксклюзивный lease до spawn и хранит его внутри `ManagedWorker`.
- Автоматический restart повторно использует тот же lease handle, не открывая endpoint второй раз.
- При успешном обычном STOP lease освобождается только после process wait/reap и join I/O threads.
- При STOP v1 lease освобождается только после ACK validation, stdout EOF, bounded process reap и успешного join I/O threads.
- При ошибке STOP/quarantine lease не сбрасывается: порт остаётся fenced, пока Supervisor удерживает quarantined Worker record.

**Добавлен regression test:**
- Linux PTY test проверяет, что Worker видит терминал через FD 198 и `AVIC_WORKER_SERIAL_FD`, может обратиться к тому же PTY через `/proc/self/fd/198`, а родительский descriptor сохраняет `FD_CLOEXEC`.
- Предыдущий DEV447 test отдельно проверяет kernel TIOCEXCL acquire/release.

**Ограничения / не считать готовым:**
- Windows COM HANDLE inheritance через `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` ещё не реализован; serial spawn на Windows сейчас явно возвращает Unsupported (fail-closed).
- C Worker ещё не переведён на чтение `AVIC_WORKER_SERIAL_FD`; Modbus RTU пока не использует этот путь и libmodbus path reopen не удалён.
- BACnet MS/TP UART/RS-485 HAL, DE/RE timing, STOP/reap hardware acceptance и Station Runtime Data Plane ingress остаются открытыми.
- DEV448–450 кодовые тесты ещё не подтверждены exact-head CI. Никакой PASS не заявляется.
- До C HAL migration нельзя считать Modbus RTU или BACnet MS/TP operational/accepted.

## DEV451–452 — Windows COM HANDLE handoff и общий Supervisor lifecycle

- Windows `WorkerProcess::spawn_with_serial_handle()` теперь дублирует уже открытый COM HANDLE через `DuplicateHandle` с inheritance enabled.
- Дубликат включается в точный `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` вместе с тремя stdio handles; широкое наследование произвольных родительских handles не используется.
- Значение handle передаётся дочернему процессу через `AVIC_WORKER_SERIAL_HANDLE`; исходный Supervisor handle остаётся собственностью `SerialLease`.
- `windows_environment_block()` добавляет только этот специально сформированный параметр к существующему allowlist окружения.
- `WorkerSupervisor::start_with_serial_endpoint()` теперь использует один lifecycle API для Unix и Windows. Lease хранится в `ManagedWorker`, повторно используется при watchdog restart и не освобождается при quarantine.
- Windows test использует временный файл как безопасный surrogate kernel handle: PowerShell пишет через унаследованный handle, а родитель проверяет содержимое того же file object. Это тест HANDLE inheritance primitive, не физический COM acceptance.
- Linux PTY regression проверяет унаследованный FD 198, доступность tty и то, что второй независимый open всё ещё блокируется TIOCEXCL.

**Оставшиеся ограничения:**
- C Modbus RTU Worker ещё не переведён с `modbus_new_rtu()+modbus_connect()` на принятый `AVIC_WORKER_SERIAL_FD/HANDLE`; до этого end-to-end serial path не подключён.
- BACnet MS/TP пока не имеет UART/RS-485 HAL, который бы конфигурировал уже открытый descriptor и реализовывал DE/RE turnaround timing.
- C Worker обязан сразу после принятия handle отключить его дальнейшее наследование для собственных дочерних процессов; этот C-side contract и tests ещё впереди.
- Exact-head Linux и Windows Rust CI для DEV448–452 не подтверждены. Ни один новый test не объявляется passed.
- Это значимый Supervisor/OS-handle foundation, но не production acceptance четырёх Workers.

## DEV453–455 — failure retention, normative SDK и Architecture Gate

- DEV453 изменил ownership передачи lease: пока spawn не завершился успешно, lease остаётся у вызывающего Supervisor. Если spawn/pipe setup возвращает ошибку, lease переносится в Supervisor-owned quarantine storage вместо автоматического drop.
- Ошибка startup cleanup больше не удаляет Worker record безусловно. При успешном подтверждённом cleanup record удаляется и lease освобождается; при failed cleanup record остаётся, quarantine не освобождает lease.
- DEV454 добавил нормативный serial handoff contract в `DRIVER_SDK_V1_IPC_CONTRACT_RU.md`: Unix FD 198, Windows HANDLE allowlist, запрет повторного открытия path, close child duplicate до STOP ACK, удержание parent lease до reap.
- DEV455 добавил Architecture Gate проверки наличия Unix/Windows handoff primitives, Supervisor lease lifecycle/restart/quarantine retention, regression test markers и нормативных SDK требований.
- Exact-head CI для DEV448–455 всё ещё не подтверждён. Rust test suite, Windows compilation, Architecture Gate и C Worker builds нельзя считать пройденными без соответствующих workflow результатов.
- PR #124 остаётся Draft; merge не выполнялся.

**Текущий честный статус:** Supervisor serial lease ownership и OS handle handoff foundation — IMPLEMENTED на уровне Rust source; regression tests — ADDED, NOT YET TESTED by exact-head CI; C Modbus RTU и BACnet MS/TP serial HAL adoption — NOT IMPLEMENTED; физическая приёмка — NOT ACCEPTED.

## DEV457–462 — quarantine/reap hardening и lifecycle regression

- DEV457: Supervisor destructor теперь повторно пытается завершить/reap quarantined Worker; lease освобождается только если cleanup и join I/O завершились успешно. При неуспешном final cleanup handle намеренно удерживается до завершения Supervisor process, а не освобождается потенциально живому Worker.
- DEV458–460: исправлены explicit drops lease после подтверждённого STOP/reap и Windows regression test import; это source-level corrections, не отдельные acceptance результаты.
- DEV459: явный STOP quarantined Worker повторяет containment/reap; только после успешного reap снимает serial lease. Startup cleanup также повторяет quarantine cleanup, а не принимает один лишь stopped flag за доказательство завершения.
- DEV461: добавлен Linux Supervisor-level PTY regression: start_with_serial_endpoint() удерживает эксклюзивный endpoint во время Worker process, второй open блокируется, а после успешного STOP/reap повторное открытие разрешается.
- DEV462: Architecture Gate теперь требует этот lifecycle test и маркеры quarantine retry / fail-closed lease retention.
- Exact-head CI для DEV457–462 пока pending/not confirmed. Новые Rust tests не засчитываются как passed до Linux и Windows Rust CI результатов; Linux-only PTY lifecycle test также требует фактического Linux job PASS.

**Текущий статус:** Supervisor-side serial lease + cross-platform OS-handle inheritance + ManagedWorker lifecycle/restart/quarantine/drop policy — IMPLEMENTED в source; Linux PTY tests и Windows shared-handle test — ADDED, NOT YET TESTED by exact-head CI. C Modbus RTU adoption и BACnet MS/TP UART/RS-485 HAL по-прежнему NOT IMPLEMENTED; production acceptance не заявляется.
