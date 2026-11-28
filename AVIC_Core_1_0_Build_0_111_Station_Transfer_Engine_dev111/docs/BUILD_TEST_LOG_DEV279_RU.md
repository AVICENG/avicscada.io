# DEV279 — BACnet/IP C Worker: первый IPC vertical slice

Дата: 28.11.2026  
Ветка: `drivers/bacnet-ip-c-worker-dev279`  
Базовая ветка: `drivers/bacnet-ip-c-worker-dev278`

## Что добавлено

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

## Что не сделано и не заявляется

- Нет typed BACnet application-tag decoder.
- Нет optional array-index поддержки в IPC read.
- Нет Discovery event stream и bounded discovery queue.
- Нет point-binding adapter и интеграции с Driver Manager / Point Runtime.
- Нет полноценной проверки реального datalink startup result и аппаратной приёмки.
- Нет Windows/Linux BACnet ReadProperty integration test против контроллера; текущая проверка протокола остаётся в отдельном probe integration job.
- C Worker не является production-ready и не включён по умолчанию.

## Проверки

- DEV279 CI run ожидается/в очереди после последнего commit; до завершения jobs native build и smoke test считаются ожидающими проверки.
- Локальная сборка в этой сессии не выполнялась.
- DEV277: на момент DEV279 ещё выполнялись 3 Windows Python matrix jobs; 20/23 jobs завершились успешно, failures не было.
- DEV278 workflow run на момент проверки не предоставил job records; результат не объявляется успешным.

## Риски для следующего цикла

- Подтвердить точные API/поведение datalink initialization и корректный stop/restart.
- Проверить compile warnings на GCC/Windows UCRT64; сохранить `-Werror`.
- Проверить TSM invoke-ID cleanup на всех путях и late response после timeout.
- Декодировать application tags с проверкой длины/типа/границ, без угадывания типов.
- Добавить интеграционный тест ReadProperty ACK/Error для самого Worker, а не только probe.

## Следующий этап DEV280

Typed value decoder + полноценные IPC acceptance tests (invalid version, scope mismatch, replay, oversized frame, invalid endpoint, timeout) + Python adapter для выбранных BACnet bindings. Подключение Driver Manager — только после этих проверок и явной engine selection, без скрытого fallback.
