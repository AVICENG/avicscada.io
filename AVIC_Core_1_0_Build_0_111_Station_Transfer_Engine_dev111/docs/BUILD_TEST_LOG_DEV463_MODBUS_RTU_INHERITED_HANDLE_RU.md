# DEV463 — Modbus RTU: использование serial handle от Rust Supervisor

Дата: 2026-12-03

## Изменения в исходниках

- Добавлен `native-workers/c-worker/src/modbus_rtu_handle.h/.c`.
- RTU C Worker больше не создаёт RTU context через `modbus_new_rtu(path, ...)` и не вызывает `modbus_connect()` для serial transport.
- При команде START RTU Worker требует `AVIC_WORKER_SERIAL_FD=198` (Linux) либо `AVIC_WORKER_SERIAL_HANDLE=<inherited HANDLE>` (Windows). Отсутствующий/некорректный handle приводит к fail-closed ошибке; открытия serial endpoint по строковому пути нет.
- Linux HAL использует только унаследованный FD 198, проверяет TTY, настраивает termios и закрывает только дочерний descriptor при STOP.
- Windows HAL использует только унаследованный HANDLE из allowlist Supervisor, проверяет COM через GetCommState, конфигурирует DCB/COMMTIMEOUTS и закрывает только дочерний HANDLE при STOP.
- Реализован Modbus RTU master read для FC1–FC4: запрос, CRC16, bounded response reads, проверка Unit ID/function/byte count/CRC, unpack bits/registers и RTS direction control.
- Modbus TCP остаётся на libmodbus без изменений.
- CMake включает новый HAL source.
- Добавлен Linux PTY integration test: RTU Worker получает FD 198, выполняет запрос и принимает ответ с проверкой CRC; negative case проверяет отклонение повреждённого CRC. Путь endpoint используется только для config identity, не для открытия.

## Архитектурная семантика

Supervisor остаётся единственным владельцем исходного serial lease. Worker использует унаследованный child FD/HANDLE и закрывает его при STOP. Supervisor освобождает parent lease только после STOP ACK, EOF/reap и cleanup по уже утверждённому lifecycle контракту.

## Ограничения, не считать закрытыми

- Exact-HEAD Linux/Windows CI ещё не подтверждён; новые тесты пока ADDED, NOT PASSED.
- Linux PTY test проверяет программный путь и CRC, но не физический RS-485 адаптер.
- Windows HAL собран в CI ещё не подтверждён; физический COM acceptance и проверка DuplicateHandle на реальном COM остаются обязательными.
- RTS polarity/timing требует аппаратной проверки на конкретном RS-485 адаптере.
- Нужны fault-injection тесты: потеря FD/HANDLE, неверный handle type, частичный ответ, timeout, CRC error, неверный Unit ID, аварийное завершение Worker и STOP/reap.
- BACnet MS/TP пока не переведён на этот HAL; отдельная MAC/FSM интеграция и DE/RE turnaround acceptance остаются следующей задачей.

Статус DEV463: SOURCE IMPLEMENTED / EXACT-HEAD CI PENDING / HARDWARE NOT ACCEPTED.
