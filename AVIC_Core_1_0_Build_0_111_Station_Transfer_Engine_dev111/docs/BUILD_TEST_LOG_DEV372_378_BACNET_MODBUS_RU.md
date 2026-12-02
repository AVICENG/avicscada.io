# AVIC Core — журнал DEV372–DEV378: BACnet и Modbus

Дата: 2026-12-02
Ветка: `feature/c-native-workers-next-wave-dev353b`
PR: #124 (Draft)

## DEV372 — Windows Modbus C Worker link

- В `native-workers/c-worker/CMakeLists.txt` добавлен `ws2_32` к Windows target вместе с `Rpcrt4`.
- Причина: C Worker использует Winsock `select/recv` в TCP MEI receive path.
- На точном HEAD `de566e7385ee89b66d115c2ed580f62e1b40a0dc` Linux C libmodbus Worker job прошёл: **14 passed, 1 skipped**.
- Включённый suite покрывает Modbus TCP, RTU Linux PTY round-trip с CRC16, два Unit ID на одной serial session, allowlist и negative configuration cases.
- Тот же suite прошёл под ASan/UBSan/LeakSanitizer: **14 passed, 1 skipped**, `detect_leaks=1`, без sanitizer failure.
- Windows UCRT64 job для этого HEAD оставался в очереди; точный результат ещё не подтверждён.

## DEV373 — отдельный BACnet/IP C Worker CI

Добавлен `.github/workflows/bacnet-ip-c-worker-ci.yml`:
- Linux и Windows UCRT64 сборка отдельного `bacnet-c-worker` target;
- CTest value codec;
- fail-closed IPC negative acceptance;
- Linux интеграция с `bacserv`, собранным из того же pinned Steve Karg BACnet Stack commit.

На HEAD `de566e7385ee89b66d115c2ed580f62e1b40a0dc` Linux job прошёл:
- C Worker и pinned `bacserv` собраны;
- фактический C Worker ReadProperty ACK подтверждён;
- Device Object_Name получен из симулятора;
- BACnet Error для несуществующего property сохранён как ошибка, не как GOOD value.

Windows UCRT64 на HEAD `de566e7385ee89b66d115c2ed580f62e1b40a0dc` также прошёл: C Worker собран, CTest 1/1, IPC smoke lifecycle passed, negative IPC acceptance **11 cases passed**. Hardware acceptance отсутствует.

## DEV374–DEV375 — MS/TP serial configuration correctness

- Валидатор MS/TP теперь принимает только 8N1: 8 data bits, no parity, 1 stop bit.
- Parity E/O и 2 stop bits отклоняются.
- Добавлена скорость 76800 baud.
- Тесты проверяют отказ от E/O parity и двух stop bits, а также принятие 76800 baud.

## DEV376 и DEV378 — pinned MS/TP stack build

- MS/TP CMake target теперь собирает отдельный pinned Steve Karg BACnet Stack commit `45f9831996f1a17504a790da91a4113f2974595c`.
- Для MS/TP target: `BACDL_MSTP=ON`, `BACDL_BIP=OFF`; BIP worker остаётся с обратной конфигурацией.
- Linux target использует POSIX `_DEFAULT_SOURCE` для upstream APIs `clock_gettime`, `clock_nanosleep`, `pthread_condattr_setclock`, `lstat/readlink`.
- На HEAD `adfb05287e64f6b2669e6c086c56e26eab4eb9d9` MS/TP CI прошёл на **Windows и Linux**: upstream stack и Worker target собраны, CTest прошёл на обеих платформах; Linux CTest **1/1 passed**.
- Это подтверждает кроссплатформенную сборку pinned stack и конфигурационный тест, но не реальный token passing, serial lifecycle или BACnet MS/TP обмен.

Важно: этот CTest проверяет конфигурацию, а не физический MS/TP обмен. `main.c` пока остаётся NOT_READY entrypoint.

## DEV377 — upstream license audit

Создан `docs/architecture/BACNET_MSTP_UPSTREAM_LICENSE_AUDIT_RU.md`.
Проверены license readme и SPDX headers выбранных файлов. Upstream license readme допускает linking BACnet library с proprietary code, но требует раскрывать распространяемые изменения GPL-with-exception core code. Полный file inventory, SBOM, notices и release compliance остаются обязательными.

## Историческая модель Modbus, superseded DEV386

Формулировки ниже о «одном бинарнике» относятся к историческому состоянию DEV372–DEV382 и больше не описывают целевую архитектуру. DEV386 разделил Modbus TCP и Modbus RTU на два самостоятельных executable: avic-modbus-tcp-c-worker и avic-modbus-rtu-c-worker. Оба используют общий libmodbus/C source и общий Host Control IPC contract, но имеют разные compile-time transport profiles, отдельные регистрации Driver Manager и отдельные OS processes. Совместное использование одного бинарника запрещено. Результаты CI старых SHA относятся к прежней сборке и не подтверждают DEV386.

## Остаточные блокеры — не закрывать готовность преждевременно

### Modbus TCP/RTU
- Протокольный C Worker и read-only функции присутствуют; один бинарник обслуживает независимые Driver ID `modbus-tcp` и `modbus-rtu`.
- Linux simulator/PTy CI подтверждён на указанном HEAD.
- Windows UCRT64, sanitizers, реальные TCP/RS-485 устройства, unplug/replug, bus contention, soak/latency и hardware acceptance не подтверждены.
- Текущий Python NativeDriverWorker launcher/adapter остаётся переходной интеграцией; это не подтверждает окончательное process ownership Rust Supervisor и serial lease.

### BACnet/IP
- Отдельный C Worker: Who-Is discovery/полный discovery event stream ещё не закрыт; текущая подтверждённая vertical slice — direct ReadProperty + typed codec и simulator ACK/Error.
- COV, полноценная segmentation, BBMD/Foreign Device, routed networks, supervisor-owned lifecycle/data-plane ingress и hardware acceptance не закрыты.
- Windows CI и полный negative/soak/hardware acceptance остаются обязательными.

### BACnet MS/TP
- Отдельный target собирает pinned upstream MS/TP datalink/RS-485 port code, но Worker ещё не запускает этот stack.
- Не реализованы IPC lifecycle, serial lifecycle/config application, Supervisor serial lease, Station Runtime ingress, point ReadProperty/response correlation, recovery/fencing, MS/TP token timing acceptance.
- Нет PTY MS/TP simulator, virtual COM acceptance или физического RS-485 test.
- CI 1/1 сейчас означает только config validation; не означает работающий BACnet MS/TP Worker.

### Общие ворота PR #124
- PR остаётся Draft.
- Architecture Gate и Rust formatting/unit workflow имеют отдельные текущие failures; их нельзя игнорировать при решении о merge.
- Ни один из этих протоколов не объявляется промышленно принятым до полного Windows/Linux exact-head CI, архитектурной приёмки, fault/soak и hardware acceptance.

## Статусы

| Направление | SPECIFIED | IMPLEMENTED | TESTED | ACCEPTED |
|---|---|---|---|---|
| Modbus TCP | Да | Read-only C Worker | Linux 14 passed / 1 skipped на HEAD de566 | Нет |
| Modbus RTU | Да | Read-only C Worker + PTY tests | Linux PTY в составе 14 passed | Нет |
| BACnet/IP | Да | C Worker direct ReadProperty/typed codec | Linux simulator ACK/Error на HEAD de566 | Нет |
| BACnet MS/TP | Да | Config validator + pinned stack build | Linux config CTest 1/1 на HEAD adfb | Нет |
