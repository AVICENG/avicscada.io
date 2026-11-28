# Журнал сборки и испытаний AVIC Core — DEV277

Дата: 28.11.2026
Ветка: `drivers/bacnet-ip-c-worker-dev277`
PR: [#12 — DEV277 C Worker memory-safety gates](https://github.com/AVICENG/avicscada.io/pull/12)
Базовый HEAD: `3c99501035c8095ac2ef68c21fb869e1b257c6da`
Текущий HEAD: `7a5e52497700a838f866eb6834baec7d5c696550`

## Назначение

Усилить обязательную проверку безопасности памяти для нативных C-драйверов, не меняя их сетевой протокол, IPC-контракт и штатные Release-сборки.

## Изменения

1. В `rust/avic-communication-engine/c-worker/CMakeLists.txt` добавлен опциональный параметр `AVIC_ENABLE_SANITIZERS`.
2. Для GCC/Clang параметр включает AddressSanitizer и UndefinedBehaviorSanitizer с сохранением frame pointer.
3. В `.github/workflows/avic-core-ci.yml` добавлена отдельная Linux-задача ASan + UBSan + LeakSanitizer.
4. Новая задача собирает C Worker в Debug и запускает существующую `tests/test_c_modbus_worker_dev223.py` с проверкой утечек и остановкой при первой диагностике санитайзера.

## Испытания и статус

- Изменения записаны в Git двумя коммитами: CMake sanitizer option и отдельный CI gate.
- PR #12 создан как Draft, база — ветка драйверной серии DEV276.
- CI DEV277: run `46169294363`, на момент записи ожидает выполнения.
- CI DEV276: run `46167566556`, на момент записи ещё выполняет Windows Python test matrix; завершённые задачи были успешны.
- Локальный запуск санитайзированной сборки в этой сессии не выполнялся.
- ASan/UBSan/LeakSanitizer gate НЕ объявляется пройденным до фактического успешного CI.

## Влияние на готовность драйверов

Это повышение качества инженерной проверки C-кода, а не автоматическое повышение функциональной готовности Modbus/BACnet/MQTT. Статусы протоколов не меняются на основании одного добавленного workflow.

## Следующие шаги

1. Дождаться DEV276 CI и DEV277 sanitizer CI.
2. При ошибке санитайзера исправить источник, повторить тесты и CI.
3. После подтверждения gate распространить такой же подход на остальные C Worker и парсеры.
4. Продолжить BACnet C IPC Worker как отдельный функциональный этап; текущий BACnet C probe не выдавать за полноценный AVIC Worker.

## Ограничения

- Пока добавлен Linux GCC sanitizer gate; эквивалентные Windows ASan/CRT diagnostics и ARM64 проверка остаются открытыми.
- LeakSanitizer проверяет процессы в охваченной тестовой матрице; это не заменяет длительный soak и аппаратную приёмку.
- Реальные BACnet/Modbus/MQTT устройства в этом DEV277 изменении не тестировались.
