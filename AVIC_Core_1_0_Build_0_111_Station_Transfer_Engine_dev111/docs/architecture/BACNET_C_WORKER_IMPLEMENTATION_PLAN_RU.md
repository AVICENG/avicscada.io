# AVIC — план реализации BACnet/IP C Worker

Дата: 28.11.2026  
Ветка: `drivers/bacnet-ip-c-worker-dev279`

## Цель

Перенести BACnet/IP протокольную работу в отдельный нативный C11 Worker на базе Steve Karg BACnet Stack. Python остаётся только в Driver Manager, супервизии процесса, IPC и публикации в Point Runtime. Старые Python/Rust пути не удаляются до подтверждённого parity.

## Текущая исходная точка

- `bacnet-stack-probe` — диагностический C probe; Linux/Windows сборка и Linux `bacserv` ACK/Error integration проходят.
- DEV279 добавил отдельный `bacnet-c-worker` target на том же закреплённом Steve Karg commit.
- DEV279 реализует IPC v1 lifecycle, scope/generation/sequence fencing, секретный-key rejection, read-only configure/start/read/stop/shutdown и direct IPv4 ReadProperty.
- ACK пока возвращает ограниченный `application_data_hex`; typed application-tag decoder и binding adapter не реализованы.
- Worker пока не подключён к Driver Manager. DEV279 добавил Linux + Windows UCRT64 build и IPC lifecycle smoke-test jobs; окончательные результаты ожидаются в CI.
- Rust BACnet worker делает discovery + чтение Object_List/свойств всего устройства на каждый poll. Для большого устройства это лишний трафик и неприемлемая основа для масштабирования.
- Python BACnet adapter читает отдельные свойства по bindings, но пока не использует новый C Worker.
- DEV276: CI run `46167566556` завершён успешно, 22/22 jobs.
- DEV277: Linux ASan/UBSan/LeakSanitizer job `141055964334` в run `46169356314` завершилась успешно. Полный DEV277 workflow на момент фиксации ещё выполняет Windows Python jobs.

## Целевая граница C Worker

Один процесс на DriverInstance, один IPC v1 scope и generation. Никакого доступа к Point Runtime из C процесса.

### IPC lifecycle

1. `initialize`: проверить contract/version, UUID worker_id, scope и generation.
2. `configure`: принять только BACnet/IP transport settings; секреты в конфигурации запрещены.
3. `start`: инициализировать стек/UDP datalink; подтвердить RUNNING только после успешной инициализации.
4. `read`: выполнить ограниченную транзакцию ReadProperty для одного объекта/свойства.
5. `discover`: отдельная команда обнаружения; в следующем этапе — асинхронные `device_discovered` события с монотонной sequence.
6. `stop`/`shutdown`: остановить приём, закрыть datalink и освободить все ресурсы; повторный start должен быть предсказуемым.

Worker обязан отклонять replay/out-of-order sequence, чужие scope/generation, неверную версию IPC, malformed/oversized frames, секретные поля и неподдерживаемые команды. Запись BACnet запрещена.

## Этапы реализации

### DEV278-A / DEV279 — IPC + ReadProperty vertical slice

- DEV279 создал отдельный C11 executable и native build jobs для Linux/Windows.
- Реализован IPC v1 lifecycle и ReadProperty read-only для заданных IPv4 endpoint/device/object/property.
- Различаются BACnet Error, Abort, Reject, TSM timeout и общий timeout/malformed ACK.
- На этом шаге возвращается ограниченный raw application payload в hex; это НЕ typed Point Runtime sample.
- Пока нет adapter/Driver Manager integration, discovery event stream, typed decoding и hardware acceptance.

### DEV280 — typed application values

- Декодер вынесен в независимый модуль `value_codec.c`.
- Поддерживаются Null, Boolean, Unsigned, Signed, Real, Double, Enumerated, CharacterString UTF-8, OctetString HEX и BitString Boolean array.
- Принимается только одно полное application value; malformed, truncated, trailing bytes, context-specific и unsupported tags отклоняются.
- Добавлены Linux/Windows CTest codec tests и Linux ASan/UBSan/LSan gate.
- Не поддерживаются пока Date/Time/DateTime, ObjectIdentifier, constructed types, arrays, RPM и segmented APDU.

### DEV281 — явный C engine и bindings adapter

- Добавлен отдельный BacnetCWorkerPointAdapter, использующий общий IPC process supervisor, но отдельный BACnet executable.
- Один изолированный Worker запускается на уникальную комбинацию IPv4 endpoint + Device Instance; несколько точек одного устройства читаются отдельно по своим binding (не Object_List и не опрос всех объектов).
- Декодированный typed_value валидируется повторно на Python границе; применяются scale/offset только к числовым значениям.
- Driver Manager получил отдельную регистрацию register_bacnet_c_worker_command() и явный engine="c". C путь не использует Modbus C Worker и не имеет fallback на Python/Rust.
- До чтения Status_Flags успешные samples публикуются как UNCERTAIN, не как GOOD. Это намеренное fail-safe поведение.
- Добавлены тесты адаптера: typed numeric/Boolean, группировка по endpoint/device, адресные ReadProperty bindings, malformed typed payload, array-index rejection, явный выбор C engine и запрет скрытого fallback.
- Worker пока не имеет автоматического restart/recovery и не читает Status_Flags; production acceptance не заявляется.

### DEV282 — Status_Flags и AlarmService

- C Worker использует тот же ReadProperty путь для property 111 (Status_Flags); BitString декодируется в массив Boolean.
- Adapter читает Status_Flags один раз на BACnet object за poll cycle и кэширует результат для bindings этого объекта.
- Качество: out_of_service → DISABLED; fault → BAD_COMMUNICATION; overridden → UNCERTAIN; все три false → GOOD; отсутствующие/ошибочные/неверные flags → UNCERTAIN.
- in_alarm передаётся в Core AlarmService как стабильная тревога по ключу bacnet.in_alarm; при снятии флага тревога возвращается в норму.
- Ошибка чтения Status_Flags не теряет успешно прочитанное значение, но запрещает GOOD и фиксируется в diagnostics.
- Добавлены тесты качества и жизненного цикла тревоги.

### DEV283 — endpoint correctness и фактический simulator ACK/Error

- При подготовке реального simulator acceptance найден и исправлен блокирующий дефект: один UDP port ошибочно использовался одновременно для локального bind и удалённого контроллера.
- IPC configure теперь требует отдельные `port` (удалённый BACnet/IP endpoint) и `local_port` (локальный UDP bind Worker).
- Adapter назначает каждому изолированному Worker отдельный свободный локальный UDP port; C BACnet Stack слушает `local_port`, а ReadProperty отправляет на удалённый `host:port`.
- Добавлен `tools/bacnet_c_worker_simulator_integration.py`: фактический C Worker поднимается через IPC и проверяется против upstream Steve Karg `bacserv` — Device Object_Name ReadProperty ACK и Error для property 511.
- Linux CI собирает upstream simulator из той же закреплённой версии BACnet Stack и запускает integration именно для C Worker, а не только для диагностического probe.
- Adapter tests проверяют назначение разных локальных UDP портов разным Worker.
- Журнал: `docs/BUILD_TEST_LOG_DEV283_RU.md`.
- CI для этой ветки ожидает подтверждения; локальные тесты в этой сессии не выполнялись.
- Следом остаются IPC negative acceptance (replay/scope/generation/malformed/oversized), restart/backoff, Windows simulator parity и hardware acceptance.

### Следующий этап — DEV284: IPC negative acceptance + worker restart/recovery

- Отдельные каталоги `bacnet-c-worker/src` и `CMakeLists.txt`; не смешивать BACnet с libmodbus Worker.
- Повторно использовать Steve Karg Stack из закреплённого commit и Jansson для IPC.
- Реализовать IPC v1 framing/identity/sequence/generation, configure/start/stop/shutdown.
- ReadProperty: direct IPv4 endpoint, Device Instance, object type/instance, property id, optional array index, bounded timeout.
- Возвращать типизированное значение и transport/protocol diagnostics; Error/Abort/Reject/timeout различать, не превращать в GOOD.
- Начальный поддерживаемый набор значений: Boolean, Unsigned, Signed, Real, Double, Enumerated, CharacterString, BitString. Неизвестные/неподдержанные application tags возвращать как явную ошибку декодирования, не угадывать тип.
- Подключить к Driver Manager как `engine=c` только после тестов C IPC и адаптера.
- Сохранить Python/Rust как явно выбранные временные варианты, без скрытого fallback.

### DEV278-B — Discovery и point polling

- Who-Is/I-Am discovery с bounded диапазоном/таймаутом и лимитом результатов.
- Асинхронные discovery events; ограниченная очередь, критические события не терять молча.
- Discovery отделить от cyclic polling.
- Polling читает только заданные bindings, а не полный Object_List каждого устройства на каждом цикле.
- Добавить статусные свойства и quality mapping: out_of_service → DISABLED; fault → BAD_COMMUNICATION; overridden → UNCERTAIN; неполные/неизвестные flags → UNCERTAIN. in_alarm передавать Alarm Manager отдельно.
- Сохранять timestamp, protocol status и качество раздельно.

### DEV278-C — надёжность и производительность

- APDU negotiation, RPM с fallback на RP, segmentation только после подтверждения negotiated limits.
- TSM invoke-id lifecycle, duplicate/late replies, cancellation и timeout.
- Reconnect/backoff без повторного выполнения физически опасных действий; Worker read-only.
- Ограничения на число устройств, bindings, inflight transactions, UDP payload и память.
- Проверки malformed BVLC/NPDU/APDU, fuzzing парсеров, ASan/UBSan/LeakSanitizer.
- Windows/Linux CI, затем ARM64, soak и аппаратная приёмка.

## Обязательные тесты

- IPC handshake, invalid version, invalid UUID, scope mismatch, stale generation, replayed sequence.
- Configure с секретным полем, неверными IP/портом/timeout и повторная конфигурация во время RUNNING.
- ReadProperty ACK для каждого поддерживаемого типа; BACnet Error, Abort, Reject, timeout, malformed/truncated ACK.
- Неверный Device Instance, неверный object/property id, array index и поздний ответ после timeout.
- Stop/shutdown во время ожидания; отсутствие утечек и зависшего процесса.
- Point Runtime: GOOD только при корректном ответе и корректном декодировании; потеря связи переводит качество в BAD_COMMUNICATION; неизвестные status flags не становятся GOOD.
- Windows/Linux native builds; затем интеграционные тесты на реальном контроллере с моделью/firmware и сетевым журналом.

## Ограничения до завершения

До закрытия DEV278-A BACnet C Worker не считается интегрированным. До DEV278-B нельзя заявлять discovery event stream и масштабируемый point polling. До DEV278-C и hardware acceptance нельзя заявлять промышленную готовность, RPM/segmentation parity или аппаратно подтверждённую надёжность.

## Правило миграции

Старые реализации не удалять и не менять default engine на C до успешных parity tests, регрессии всех запусков, подтверждённого quality mapping и аппаратной приёмки. Ни один отказ C Worker не должен незаметно переключать драйвер на другой протокольный runtime.


### DEV293 — BACnet/IP Who-Is / I-Am в C Worker

- В BACnet C Worker добавлен IPC command `discover`; сетевой Who-Is отправляется библиотекой Steve Karg BACnet Stack через `Send_WhoIs`.
- I-Am принимает собственный bounded collector вместо cache-only `handler_i_am_bind`. Для каждого ответа проверяются BACnet I-Am поля, фиксируются Device Instance, Vendor ID, Max APDU, segmentation и фактический IPv4:UDP source endpoint.
- Результаты дедуплицируются по Device Instance; массив ограничен 128 устройствами. IPC-запрос ограничивает Device Instance range, timeout и max_devices. Ошибочные границы/таймауты отклоняются до отправки сетевого запроса.
- Новый вызов `NativeDriverWorker.discover_devices()` использует тот же IPC scope, correlation, sequence и process supervisor. Протокольный обмен остаётся внутри C Worker.
- Добавлена интеграция с upstream `bacserv`: C Worker должен обнаружить Device Instance 123 через Who-Is/I-Am, вернуть endpoint и Vendor ID, после чего существующие ReadProperty ACK и BACnet Error проверки продолжаются в той же сессии.
- IPC smoke дополняется негативной проверкой некорректного диапазона Who-Is.
- Это bounded request/response discovery, не постоянный asynchronous event stream. Автоматическое создание Devices/Points в Network Manager и миграция старого Python discovery клиента ещё не выполнены.
- Windows native build должен подтвердить компиляцию нового обработчика; реальный simulator integration запускается Linux CI. Аппаратное обнаружение на BACnet сети ещё не проверено.

**Политика движков:** все полевые протоколы реализуются на C; KNX — единственное исключение (Python/xknx). Python discovery clients для BACnet/Modbus не являются разрешённым runtime fallback и подлежат миграции на C Worker с сохранением UI/API возможностей.
