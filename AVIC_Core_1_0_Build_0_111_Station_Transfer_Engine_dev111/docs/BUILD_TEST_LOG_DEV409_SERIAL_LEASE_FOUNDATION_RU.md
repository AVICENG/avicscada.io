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
