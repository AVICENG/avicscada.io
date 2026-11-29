# DEV290 — журнал сборки и испытаний

Дата: 29.11.2026  
Ветка: `drivers/c-network-discovery-migration-dev290`  
PR: https://github.com/AVICENG/avicscada.io/pull/25  
База: DEV289, commit `9f0ac4693a66ddd8aa0970e1a20ea608aa3e3b72`

## Цель этапа

Усилить отказоустойчивость BACnet C Worker и подготовить перенос сетевого обнаружения BACnet/IP и Modbus TCP из Python в C. Протокольные реализации остаются C-only; единственное исключение — KNX на Python/xknx.

## Изменения

- В BACnet C Worker Adapter добавлено удержание ссылок на orphan Worker, если после ошибки запуска нельзя подтвердить завершение процесса.
- Перезапуск блокируется, пока предыдущий процесс не подтверждённо завершён. При неопределённом состоянии новый процесс не запускается.
- Поколение Worker и счётчик попыток не продвигаются при блокировке перезапуска из-за возможного живого старого процесса.
- Закрытие Adapter повторяемо при ошибке завершения процесса или перехода качества точек.
- Добавлены регрессионные тесты на запрет перезапуска при живом/неподтверждённом процессе и на удержание orphan handle.
- Исправлен Windows-sensitive тест supervisor: запуск дочернего Python-процесса выполняется с безопасным startup timeout, а короткий timeout 0,2 с включается после успешного handshake — непосредственно перед зависшим read. Это отделяет проверку тайм-аута чтения от непредсказуемой задержки запуска процесса.

## Проверки GitHub Actions

Первый прогон DEV290: run `46229065691`.

Подтверждены успешные задания:
- BACnet/IP C Worker native build — Windows и Ubuntu.
- BACnet Stack C probe — Windows, Ubuntu и ASan/UBSan/LeakSanitizer.
- BACnet/IP C Worker — ASan/UBSan/LeakSanitizer.
- C libmodbus Worker — Ubuntu, Windows UCRT64 и ASan/UBSan/LeakSanitizer.
- Paho MQTT C native probe — Ubuntu и Windows.
- Paho MQTT C Worker + Mosquitto — Ubuntu; Paho MQTT C Worker — Windows MSVC.
- OPC UA open62541 native probe — Ubuntu и Windows UCRT64.
- Siemens S7 C-only policy — Ubuntu и Windows.
- Python 3.11 и 3.13 — Ubuntu и Windows; Python 3.12 Ubuntu.

Один отказ: полный Python regression на Windows + Python 3.12 — 31 560 passed, 22 skipped, 1 failed. Причина локализована в тесте `test_worker_timeout_records_failure_and_termination_action`: timeout 0,2 с применялся уже во время старта дочернего процесса, поэтому на медленном Windows runner истекал на IPC initialize до начала сценария зависшего read. Это тестовая гонка, а не отказ C-компиляции BACnet/Modbus.

Исправление внесено отдельным commit:
`9b7d9ccdca958a5a5b1cd45bfe0b842a050bef10`.

Повторный полный CI для исправленного HEAD завершён успешно: run `46230861124`, **25/25 jobs success, 0 failures**. В том числе завершились все три Windows Python full regression jobs. DEV290 получил зелёный автоматический CI.

Зелёный CI подтверждает сборку/автотесты, но не аппаратную приёмку и не завершение BACnet/Modbus Discovery.

## Текущее состояние протоколов

### BACnet/IP

- C Worker существует на базе Steve Karg BACnet Stack.
- Подтверждены native builds для Windows/Linux, ReadProperty ACK и BACnet Error в интеграционном обмене с bacserv (предыдущий DEV283).
- Worker restart fencing усилен.
- Не завершены: публичная IPC-команда Who-Is, сбор и корреляция I-Am, обнаружение устройств, чтение Device Object identity properties и Object_List через C Worker.
- Python сетевой клиент `avic_core/network/bacnet_ip.py` пока остаётся для действующих инженерных сценариев; его нельзя считать финальным полевым runtime.

### Modbus TCP/RTU

- C Worker на libmodbus поддерживает чтение функций 1/2/3/4.
- RTU: один Worker и одна SerialPortLease на физическую RS-485 шину; несколько Unit ID обслуживаются последовательно одним Worker.
- Разделение запросов по Unit ID и allowlist реализованы.
- Подтверждены Linux PTY multi-slave сценарий, изоляция Unit ID и C Worker tests в DEV289; DEV289 CI — 25/25 jobs success.
- Не завершены: MEI 0x2B/0x0E Read Device Identification в C и миграция сетевого Discovery/диагностики из Python `avic_core/network/modbus_tcp.py`.
- Физическая RS-485 приёмка с реальными устройствами ещё не проведена.

### Остальные протоколы

- MQTT C Worker имеет отдельные native/integration проверки с Mosquitto; безопасность TLS/SecretStore handoff и полный production acceptance остаются отдельными задачами.
- OPC UA open62541 и Siemens S7 сейчас подтверждены только native probe / C-only policy в этом CI, а не как законченные полевые драйверы.
- KNX остаётся единственным Python/xknx драйвером.
- Наличие probe или C-only policy не означает готовность полноценного драйвера.

## Обязательные критерии «зелёного протокола»

1. Протокольный обмен реализован только в C Worker (кроме KNX).
2. Windows и Linux native build.
3. Реальные интеграционные round-trip тесты с simulator/server, а затем физическим оборудованием.
4. Корректная обработка BAD/STALE/GOOD и запрет использования non-GOOD данных в управлении.
5. Изоляция отказа одного устройства от остальных устройств шины/станции.
6. Ограниченные тайм-ауты, reconnect, watchdog по прогрессу, bounded restart/backoff/circuit breaker.
7. Generation fencing и подтверждение завершения старого процесса до захвата эксклюзивного ресурса.
8. Повторный запуск без потери конфигурации, bindings и состояния Point Runtime; GOOD только после валидного чтения.
9. Отсутствие автоматического повтора неопределённых write-операций; текущий режим драйверов — read-only.
10. Полный regression CI, sanitizers для C, soak и аппаратная приёмка.

## Ограничения и статус

- Локальные pytest/CMake в этой сессии не запускались; приведены только результаты GitHub Actions.
- Нет аппаратной приёмки BACnet-контроллера и физической RS-485 шины на DEV290.
- Полный перенос BACnet/Modbus Discovery на C не выполнен.
- DEV290 — промежуточный этап, PR остаётся Draft, merge запрещён до зелёного CI и review.
- Приоритет следующей разработки: BACnet Who-Is/I-Am + Device identity/Object_List на C; затем Modbus MEI 0x2B/0x0E и C Discovery. Параллельно сохранить и расширять регрессию отказоустойчивости.
