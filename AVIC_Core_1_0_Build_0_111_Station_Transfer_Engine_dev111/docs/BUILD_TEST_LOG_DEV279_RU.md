# DEV279 / DEV280 — BACnet/IP C Worker: IPC + typed application values

Дата: 28.11.2026  
Ветка: `drivers/bacnet-ip-c-worker-dev279`  
Базовая ветка: `drivers/bacnet-ip-c-worker-dev278`

## Что добавлено

### DEV279 — IPC vertical slice

1. Создан отдельный native target `rust/avic-communication-engine/bacnet-c-worker`; Modbus C Worker не изменялся.
2. Используется тот же закреплённый commit Steve Karg BACnet Stack, что и в диагностическом probe.
3. Добавлен IPC v1: length-prefixed JSON frames, UUID worker identity, installation/project/station/driver scope, generation fencing, входная и выходная sequence.
4. Добавлены lifecycle команды initialize/configure/start/read/stop/get_status/shutdown.
5. Конфигурация принимает только BACnet/IP endpoint, port, Device Instance и bounded timeout. Secret-like keys запрещаются.
6. Worker read-only: write/write_point возвращают WRITE_DISABLED.
7. ReadProperty адресуется напрямую к заданному IPv4 endpoint и одному object/property. Раздельно обрабатываются ACK, BACnet Error, Abort, Reject, TSM timeout и общий timeout/malformed ACK.
8. В ответе ACK пока передаётся ограниченный raw application payload в hex. Это промежуточный transport payload, НЕ типизированная точка и НЕ значение Point Runtime.
9. Добавлены Linux/Windows UCRT64 native build jobs и IPC lifecycle smoke test. В smoke test проверяются correlation/sequence/identity, секретное поле, переполненный/некорректный IPv4, старт/стоп и запрет записи.
10. Дополнительная статическая проверка исправила обслуживание BACnet datalink timer (не чаще фактической секунды), условное освобождение TSM invoke ID, overflow-safe IPv4 parser и fail-closed проверку локального BACnet/IP endpoint после инициализации.

### DEV280 — типизированное декодирование

1. Декодер вынесен в отдельные `src/value_codec.c` и `src/value_codec.h`, не смешан с IPC транспортом.
2. Используется официальный `bacapp_decode_application_data`; принимается ровно одно полное application value, без trailing bytes и context-specific payload.
3. Реализованы типы Null, Boolean, Unsigned, Signed, Real, Double, Enumerated, CharacterString (UTF-8), OctetString (hex) и BitString (массив Boolean).
4. Каждый typed value содержит `value_type`, `value`, `raw_hex`; Unsigned выше INT64_MAX передаётся десятичной строкой с `value_encoding=decimal_string`, без потери точности.
5. NaN/Infinity, malformed/truncated payload, несколько значений в одном payload и пока не поддерживаемые BACnet типы отклоняются.
6. Добавлен отдельный CTest target с тестами типов и негативных сценариев; запускается на Linux и Windows UCRT64.
7. Исправлены ошибки CI: добавлен `h_apdu.h` для APDU handlers, устранён `-Wmisleading-indentation`, для Linux BACnet Stack включён `_DEFAULT_SOURCE` (порт использует `timezone` и `tm_gmtoff`).
9. Следующий Linux CI запуск выявил два дефекта CTest target: отсутствовал include path для `value_codec.h`, а проверка `uint8_t bits_used > 256` была заведомо недостижимой и ломала `-Werror`. Добавлен `src` include path для теста и удалено невозможное сравнение. Исправления отправлены; повторный CI ожидается.
8. Добавлен отдельный BACnet Worker ASan/UBSan/LeakSanitizer CI job для codec и IPC smoke test.

## Что не сделано и не заявляется

- Date, Time, DateTime, ObjectIdentifier, сложные constructed types и массивы пока не декодируются в типизированный JSON.
- Нет optional array-index поддержки в IPC read.
- Нет Discovery event stream и bounded discovery queue.
- Нет point-binding adapter и интеграции с Driver Manager / Point Runtime.
- Нет полноценной проверки реального datalink startup result и аппаратной приёмки.
- Нет Windows/Linux BACnet ReadProperty integration test против контроллера; текущая проверка протокола остаётся в отдельном probe integration job.
- C Worker не является production-ready и не включён по умолчанию.

## Проверки

- DEV279/280 native CI выявил ошибки Linux/Windows compile и CTest: они исправлены отдельными commits; повторный CI ещё ожидается.
- Локальная сборка в этой сессии не выполнялась; сборка и тесты проверяются в GitHub Actions.
- DEV277 workflow run `46169356314` завершён успешно: 23/23 jobs, включая Windows Python matrix.
- DEV278 workflow run на момент проверки не предоставил job records; результат не объявляется успешным.

## Риски для следующего цикла

- Подтвердить точные API/поведение datalink initialization и корректный stop/restart.
- Проверить compile warnings на GCC/Windows UCRT64; сохранить `-Werror`.
- Проверить TSM invoke-ID cleanup на всех путях и late response после timeout.
- Декодировать application tags с проверкой длины/типа/границ, без угадывания типов.
- Добавить интеграционный тест ReadProperty ACK/Error для самого Worker, а не только probe.

## Следующий этап DEV281

Typed adapter для выбранных BACnet bindings + IPC negative acceptance (invalid version, scope mismatch, replay, oversized frame, invalid endpoint, timeout) + BACnet simulator ReadProperty ACK/Error integration. Только после этого — изолированное подключение Driver Manager с явным выбором C engine. Подключение Driver Manager — только после этих проверок и явной engine selection, без скрытого fallback.
