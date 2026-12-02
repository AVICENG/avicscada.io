# AVIC Core — DEV386: отдельные C Workers для Modbus TCP и RTU

Дата: 2026-12-02
PR: #124 (Draft)
Ветка: feature/c-native-workers-next-wave-dev353b

## Архитектурное решение

Modbus TCP и Modbus RTU — два отдельных C Worker процесса и два отдельных executable. Один бинарник с переключением runtime-параметра protocol больше не является допустимой целевой архитектурой.

Общими могут оставаться исходный код, libmodbus, IPC framing, point conversion и общие C utilities. Не общими являются executable, compile-time transport profile и регистрация executable в Driver Manager.

## Реализация DEV386

- CMake targets:
  - avic-modbus-tcp-c-worker — AVIC_MODBUS_TCP_ONLY
  - avic-modbus-rtu-c-worker — AVIC_MODBUS_RTU_ONLY
- Compile-time guard в src/main.c требует ровно один профиль; сборка без профиля или с обоими профилями должна завершиться ошибкой.
- READY negotiation принимает только driver_id, соответствующий executable.
- Configure/read transport scope проверяется против compile-time профиля.
- DriverManager хранит независимые абсолютные пути TCP и RTU, маршрутизирует modbus-tcp только в TCP executable, modbus-rtu — только в RTU executable.
- CoreApplication получил отдельные параметры c_modbus_tcp_worker_command и c_modbus_rtu_worker_command. Старый c_worker_command — временный compatibility alias только для TCP, не для RTU.
- Каталог вычисляет c_engine_available отдельно по каждому Driver ID.
- Linux, ASan/UBSan и Windows UCRT64 workflow собирают оба executable; RTU tests получают AVIC_C_MODBUS_RTU_WORKER, TCP tests — AVIC_C_MODBUS_WORKER.
- Regression tests Driver Manager обновлены, включая проверку, что RTU выбирает отдельный RTU executable.
- Architecture Gate проверяет наличие двух targets, compile-time guard, независимые регистрации и отсутствие legacy combined CMake target.

## Тестовый статус

На момент записи DEV386 изменения отправлены в PR branch. Exact-head GitHub Actions для нового HEAD ещё не завершились; queued/in-progress не считаются passed. Локальный CMake/pytest запуск в этой сессии не выполнялся.

Обязательные подтверждения после CI:
1. Linux: оба target собираются; TCP simulator и RTU PTY suite проходят с соответствующими бинарниками.
2. ASan/UBSan/LeakSanitizer: оба target проходят протокольные и IPC tests.
3. Windows UCRT64: оба executable собираются; IPC/negative tests проходят; COM normalizer проходит.
4. Negative profile tests: TCP executable отвергает RTU driver_id/config, RTU executable отвергает TCP driver_id/config.
5. Exact HEAD: Architecture Gate и полный Core CI проходят без пропуска/ослабления ворот.

## Открытые архитектурные блокеры

Разделение executable не означает production acceptance:
- Rust Supervisor пока должен стать единственным владельцем запуска, остановки, watchdog, process identity, fencing и bounded reap.
- Serial lease для RTU должен быть перенесён из Python в Rust Supervisor; Python SerialPortLease не является production authority.
- Host Control IPC должен быть проверен на точное соответствие общему avic.driver.ipc v1 и STOP v1.
- Каждый C Worker должен передавать telemetry/events напрямую в Rust Station Runtime по Worker Data Plane v1 (AVWK, 108-byte header), без Supervisor/Python telemetry proxy.
- Worker не должен иметь disk WAL/spool; durable receipt принадлежит Station Runtime.
- Windows virtual COM и физический RS-485 acceptance, unplug/replug, bus contention, soak/latency и hardware acceptance остаются открытыми.

## Статус

| Driver | SPECIFIED | IMPLEMENTED | TESTED на DEV386 | ACCEPTED |
|---|---|---|---|---|
| Modbus TCP | Да | Отдельный C executable и compile-time профиль | Ожидается exact-head CI | Нет |
| Modbus RTU | Да | Отдельный C executable и compile-time профиль | Ожидается exact-head CI | Нет |

Никаких заявлений о промышленной готовности или аппаратной приёмке не делается. PR #124 остаётся Draft.
