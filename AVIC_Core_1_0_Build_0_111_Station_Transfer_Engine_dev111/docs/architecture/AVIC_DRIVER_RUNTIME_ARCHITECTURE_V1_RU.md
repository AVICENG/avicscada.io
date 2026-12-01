# AVIC Core — архитектура драйверов и коммуникационного Runtime v1

Статус: историческое решение от 28.11.2026; языковая политика C-only с единственным KNX/Python exception остаётся действующей, runtime ownership частично superseded  
Дата: 28.11.2026  
Область: AVIC Core 1.0, Drivers, Communication Engine, Point Runtime

## 1. Выбранная архитектура

AVIC использует обязательную архитектуру C-only для всех протокольных драйверов. Единственное исключение — KNX Python/xknx Adapter Host. Его process lifecycle управляется Rust Supervisor через отдельный runner profile, не смешанный с Native C Worker Host; Python DriverManager отвечает только за catalog/configuration/inventory. Python в Core допустим как управляющая оболочка, адаптер IPC, конфигурация и инженерная интеграция; он не реализует сетевой/полевой протокол драйвера. Rust может использоваться как инфраструктурный процессный supervisor/IPC, но не как протокольный движок.

- C — изолированные протокольные Workers для зрелых нативных библиотек и предсказуемого доступа к serial/network API. Приоритет: BACnet/IP на Steve Karg BACnet Stack, Modbus RTU/TCP на libmodbus/текущем C Worker, MQTT на Eclipse Paho C.
- Python — специализированные интеграции, где зрелая библиотека даёт существенное преимущество. KNX — отдельный Python/xknx Adapter Host/runner profile под Rust Supervisor lifecycle control. Он не запускается in-process в Python Core; Python DriverManager не является process owner. Тяжёлые и блокирующие операции не выполняются в event loop.
- Rust — инфраструктура: управление жизненным циклом Worker, IPC, контроль поколений/последовательностей, bounded queues, отказоустойчивое завершение процессов, сетевые сервисы и inter-station communication.
- AVIC Core Point Runtime — единственный авторитетный владелец текущих значений, качества и времени точек. Ни один Worker и Rust transport cache не создают независимую CVT.

## 2. Границы ответственности

| Уровень | Ответственность | Запрещено |
|---|---|---|
| C/Python Worker | Протокольный обмен, преобразование native payload в IPC, транспортная диагностика | Самостоятельно менять авторитетное состояние Point Runtime |
| Rust Communication Engine | Supervisor, IPC, очереди, generation/sequence fencing, сетевые сервисы | Хранить расходящуюся копию текущих значений точек |
| AVIC Core | Driver Manager, RBAC, лицензия, команды, качество, время, аудит, Point Runtime | Принимать данные без проверки scope/binding/generation |
| Historian/Alarm/Logic | Потребители опубликованных данных Core | Читать внутренние кэши Worker как источник истины |

Транспортный кэш допустим только как ограниченный буфер доставки с владельцем, лимитом, политикой переполнения и метриками.

## 3. IPC Contract v1

Фактическая реализация в avic_core/drivers/ipc.py задаёт контракт avic.driver.ipc версии 1:
- 4-byte unsigned big-endian length prefix;
- UTF-8 JSON envelope;
- максимальный кадр 1 MiB;
- строгая проверка схемы, UUID, UTC timestamp, generation, sequence и object payload.

Это каноническое кадрирование IPC v1. Оно устойчиво к переводам строк внутри JSON-строк и однозначно выявляет неполные кадры. Проверены текущие Rust IPC codec, C libmodbus Worker и Paho MQTT C Worker: они используют одно и то же length-prefixed JSON framing. BACnet Stack пока остаётся probe и не объявляется IPC Worker. Новые C/Python Workers обязаны реализовать тот же codec и строгую проверку envelope. Если в будущем потребуется подключить legacy NDJSON процесс, он изолируется отдельным адаптером; форматы нельзя смешивать в одном потоке.

Обязательные поля envelope v1: contract, version, message_id, kind, installation_id, project_id, station_id, driver_instance_id, worker_id, generation, sequence, sent_at, correlation_id, payload. Новые обязательные поля не добавляются в v1 без отдельного согласованного расширения; несовместимые изменения требуют версии v2.

Правила:
- UUID для message/worker/correlation; correlation_id=null для unsolicited events.
- generation — положительный номер запуска; старые поколения отбрасываются.
- sequence — монотонный поток; duplicate/regression — protocol fault, gap — диагностируемое событие.
- sent_at — RFC3339 UTC с Z. Monotonic clock применяется для timeout, deadline, duration и backoff.
- Полный scope установки/проекта/станции/драйвера/Worker сверяется Core с конфигурацией.

## 4. Значения и качество точек

Point event payload несёт point/external id, типизированное значение, quality, quality reason и временные сведения источника/приёма.

Семантика:
- GOOD — значение валидно и свежее;
- UNCERTAIN — значение доступно, но достоверность ограничена;
- BAD — значение непригодно для использования/управления.

Причины стандартизируются: INIT, UNKNOWN, COMM_LOST, STALE, CONFIG_ERROR, BAD_DATA, DEVICE_FAULT, ACCESS_DENIED, TIMEOUT, PROTOCOL_ERROR. Последнее известное значение может сохраняться, но при потере связи quality меняется на BAD/COMM_LOST или UNCERTAIN/STALE по политике точки. Нельзя выдавать сохранённое значение за свежее. Timestamp устройства, время получения Worker и время публикации Core хранятся раздельно; отсутствующее время источника не выдумывается.

## 5. Команды и безопасность

Жизненный цикл команды:
1. ACCEPTED — Core проверил права, scope, лицензию, конфигурацию и принял команду.
2. SENT — Worker подтвердил отправку в протокол.
3. CONFIRMED — получено подтверждение протокола или независимая обратная связь по политике устройства.

SENT не доказывает физическое исполнение. Для критичных команд нужны durable journal/outbox, deadline, correlation/idempotency key и политика восстановления. Нельзя безусловно повторять toggle/reset/start/stop после неопределённого результата. Exactly-once исполнение физическим устройством не обещается; используются дедупликация, безопасные повторяемые операции и сверка состояния.

Любая команда проходит RBAC, ownership/lease, interlock и безопасную политику драйвера. Discovery и чтение по умолчанию безопасны; запись — отдельная разрешённая операция.

## 6. Отказоустойчивость

- Все очереди ограничены и имеют метрики depth/overflow/drop/reject.
- Потеря IPC, malformed frame, sequence regression, identity mismatch и критическое переполнение немедленно fenced.
- Worker завершается по bounded escalation: terminate → wait → kill → wait.
- Перезапуск создаёт новое generation; старые события не перезаписывают новые данные.
- Coalescing/drop разрешён только явно заменяемой телеметрии. Команды, аварии, discovery и lifecycle events нельзя молча терять.
- Retry/backoff зависит от протокола; агрессивный общий retry-loop запрещён.

## 7. Время

UTC wall-clock timestamp используется для обмена и аудита; monotonic clock — для таймаутов и длительностей. Время устройства хранится отдельно от локального времени приёма. BACnet clock synchronization — явная функция Core Time Manager и отдельное разрешение на каждом устройстве; драйвер не синхронизирует часы скрытно.

## 8. Протокольная стратегия

### BACnet/IP — C Worker
Steve Karg BACnet Stack — базовая C-библиотека. Этапы: Who-Is/I-Am, ReadProperty, затем ReadPropertyMultiple, типы/единицы/статусы, error/quality mapping, rate limits и simulator. RPM применяется только если устройство поддерживает сервис и корректно отвечает; fallback на RP ограничен и диагностируем. MS/TP — отдельный этап после устойчивого BACnet/IP.

### Modbus RTU/TCP — C Worker
C/libmodbus — основной протокольный путь. RTU требует эксклюзивного serial ownership, явной настройки baud/parity/data/stop bits, тестов CRC/short frame/timeout/wrong slave, безопасного reconnect и Windows COM namespace. PTY/virtual COM — программная приёмка, не hardware acceptance.

### MQTT — C Worker
Eclipse Paho C. Сначала MQTT 3.1.1 TCP, затем TLS и SecretStore credentials, ACL/QoS/reconnect/retained/LWT policy и soak. Payload становится точкой только после mapping и проверки качества в Core.

### KNX — Python xknx под Python DriverManager
KNX остаётся Python/xknx driver под управлением Python AVIC Core DriverManager. Его lifecycle не передаётся Rust Supervisor и не смешивается с C Worker lifecycle. Текущий код использует in-process adapter; отдельная process isolation не утверждается этим документом. При переносе Point Runtime в Rust Station Runtime потребуется утверждённый bidirectional IPC ingress contract.

Изолированный event loop с явной привязкой к local IP/interface. Routing и Tunneling — разные режимы; route_back не считается универсальной настройкой Routing. IP forwarding/bridge между сетевыми зонами автоматически не включается. GroupValueRead учитывает read flags устройств, приоритеты и rate limits; отсутствие ответа означает unknown/stale, не ноль.

OPC UA, Siemens S7 и все будущие драйверы обязаны иметь нативный C Worker. Отсутствие зрелой C-библиотеки означает необходимость отдельного C-реализационного/аудиторского этапа, а не разрешение на Python/Rust fallback. KNX остаётся единственным исключением.

## 9. Сборка и выпуск

Релиз содержит manifest совместимости Core ↔ IPC contract ↔ Worker ↔ native library. Несовместимый Worker не запускается. Обновление атомарное, с health check, rollback и контролируемой миграцией конфигурации. Windows x64, Linux x86_64 и ARM64 тестируются отдельными матрицами; успех одной платформы не доказывает успех другой.

## 10. Условия готовности драйвера

Компиляция и loopback не означают готовность. Обязательные gates: unit/codec; positive и negative round-trip; timeout/late reply/malformed/short frame/disconnect/reconnect; generation/sequence/identity fencing; bounded queues/backpressure; Windows/Linux/ARM64 CI; Driver Manager + Point Runtime; RBAC/audit/quality; soak; физическое оборудование и документированная приёмка. Симулятор не заменяет hardware acceptance.

## 11. Порядок внедрения

1. Укрепить Native Worker Supervisor и Modbus TCP fault recovery.
2. Закрыть Modbus RTU Windows COM и serial ownership.
3. Довести BACnet C Worker: discovery, RP/RPM, datatype/unit mapping, quality/error mapping, simulator, Driver Manager → Point Runtime.
4. Довести MQTT C Worker: state synchronization, TLS/credentials, QoS/ACL и soak.
5. Довести KNX Python/xknx DriverManager path; не включать его в C Worker lifecycle.
6. Унифицировать запуск, health, diagnostics и package manifest для C Workers; KNX Python DriverManager driver остаётся единственным исключением.
7. Удалять прежние реализации только после acceptance нового пути.

## Источники и ориентиры

- Steve Karg BACnet Stack: https://github.com/bacnet-stack/bacnet-stack
- BACnet Stack FAQ: https://github.com/bacnet-stack/bacnet-stack/blob/master/doc/README.faq
- BACnet services overview: https://bacnet.org/wp-content/uploads/sites/4/2022/06/The-Language-of-BACnet.pdf
- XKNX: https://github.com/XKNX/xknx
- Eclipse Paho MQTT C: https://github.com/eclipse-paho/paho.mqtt.c
- libmodbus: https://github.com/stephane/libmodbus


## 12. Надзор за зависаниями и автоматическое восстановление

- И запись IPC-запроса в stdin, и ожидание ответа ограничены одним общим monotonic deadline. Запись выполняется отдельным writer thread, чтобы процесс, переставший читать stdin, не мог навсегда заблокировать поток Core.
- При write timeout, response timeout или protocol failure Worker немедленно fenced, затем завершается по terminate → bounded wait → kill → bounded wait.
- Если процесс не удалось подтвердить как завершённый, новый Worker не запускается. Это обязательное правило для serial/RS-485: запрещено запускать второй процесс, пока старый потенциально удерживает COM-порт.
- Причина отказа и результат завершения сохраняются в diagnostics: failure_reason, termination_action, exit_code, process_alive.
- Для polling adapters следующий цикл проверяет состояние native C Worker. Если он завершён, запускается новый process generation с новым worker_id и reset sequence guard. Старые generation не принимаются.
- Для Modbus NativeWorkerPointAdapter: три быстрые попытки с задержкой 250/500/1000 мс, затем circuit-open и медленная проба раз в 60 секунд. BACnet/MQTT adapters сохраняют собственные retry policies до общей унификации; параметры должны быть явно отражены в diagnostics.
- Для MQTT event-driven Worker watchdog отправляет bounded get_status probe каждые 10 секунд даже при отсутствии телеметрии. Если процесс жив, но завис и не отвечает, health request timeout завершает его; adapter пытается поднять новый generation с backoff. Состояние broker disconnected само по себе не перезапускает процесс: Paho reconnect остаётся ответственностью MQTT Worker.
- Stop/close ожидает ограниченное окно IPC и завершения процесса. При неосвобождённом ресурсе Driver Manager сохраняет ссылку на adapter/session и serial lease; ресурс не объявляется свободным преждевременно.
- Автоматический restart не повторяет полевые команды: текущие Workers остаются read-only. Будущий write/control runtime потребует durable command journal и reconciliation policy.
- Restart count, current generation, last restart error и next retry delay видны в diagnostics.

Это первая ступень восстановления. Она не заменяет supervisor для самого AVIC Core процесса/ОС, watchdog для зависших потоков Python вне Worker boundary, HA/станционный failover или физическое резервирование сети/питания.


### DEV276 — жизненный цикл BACnet/IP Worker session

BACnet/IP field protocol реализуется C Worker на Steve Karg BACnet Stack. Python/Rust BACnet protocol adapters не являются допустимыми runtime fallback и должны быть удалены из runtime/packaging по мере прохождения parity и регрессии. Общий процессный supervisor реализован на Python как `NativeDriverWorker`; он обслуживает только subprocess/IPC lifecycle и не содержит BACnet protocol logic.


## 13. Жёсткая политика языка протокольных драйверов (DEV286)

Это обязательное архитектурное ограничение, а не предпочтение реализации:

- BACnet/IP и BACnet MS/TP — C Worker.
- Modbus TCP и RTU — C Worker.
- MQTT — C Worker.
- OPC UA Client/Server — C Worker.
- Siemens S7 — C Worker.
- Wired M-Bus, Trend proprietary/vCNC и любые будущие протоколы — C Worker.
- KNXnet/IP — единственное исключение: Python/xknx Adapter Host под отдельным runner profile Rust Supervisor; он не является Native C Worker и не использует C SDK.

Запрещено:
- Python/Rust protocol fallback или переключатель engine для любого драйвера, кроме KNX (и KNX допускает только Python).
- Автоматически выбирать другой язык, если C Worker отсутствует/не запускается. Runtime обязан fail closed с ясной диагностикой.
- Оставлять старый Python/Rust протокольный путь доступным через Driver Manager после перехода на C Worker.

Миграция:
- Сохранённая конфигурация с engine=python/rust для не-KNX не должна молча запускать legacy реализацию. Она отклоняется с сообщением о необходимости миграции/установки C Worker.
- Старые реализации удаляются из runtime и packaging после прохождения parity/acceptance соответствующего C Worker; они не могут оставаться скрытым fallback.
- CI проверяет отсутствие альтернативных движков в Driver Manager и каталоге.

## 14. Надёжность и отказоустойчивость — обязательные уроки Siemens и Tridium

AVIC разделяет четыре независимых жизненных цикла: Core/Station Runtime, Driver Worker process, транспортное соединение и отдельное полевое устройство. Отказ нижнего уровня не должен автоматически перезапускать верхний.

1. **Device recovery:** при отказе одного slave/device изолировать его, пометить точки COMM_LOST/STALE, продолжить обслуживание остальных устройств. Не перезапускать общий Worker только из-за одного недоступного устройства.
   - **Modbus TCP:** один DriverInstance на endpoint + Unit ID и отдельный C Worker.
   - **Modbus RTU:** один DriverInstance и один C Worker на физическую RS-485/COM шину; binding может задавать собственный Unit ID из явного allowlist. Пакеты чтения группируются по Unit ID и function/address, а не смешивают разные slave. Отказ одного Unit ID помечает только его точки и не останавливает чтение следующих slave. SerialPortLease удерживается на уровне всей шины; параллельные Worker на одном COM-порту запрещены.
2. **Transport reconnect:** TCP/UDP/serial reconnect выполняется внутри C Worker по протокольной политике, с ограниченными deadline, backoff и проверкой идентичности/валидности ответа.
3. **Worker recovery:** supervisor перезапускает Worker только при смерти процесса, доказанном зависании, нарушении IPC/identity/generation или неисправимом состоянии транспорта. Протокольный Error/Reject, недоступность одного устройства и обычный timeout не должны автоматически означать restart процесса.
4. **Watchdog:** проверять не только process-alive, но и progress/heartbeat опроса. Heartbeat не должен обновляться лишь от того, что поток жив; нужен deadline завершения цикла и диагностика конкретного stuck operation.
5. **Fencing:** generation увеличивается до spawn; старый процесс должен быть подтверждённо завершён до запуска нового, особенно при эксклюзивном serial/RS-485 ресурсе. Старые generation/sequence не могут публиковать точки.
6. **Bounded recovery:** ограниченные быстрые попытки, затем exponential backoff и circuit-breaker/slow probe; отсутствие бесконечного быстрого restart-loop. Счётчики и следующая попытка видимы инженеру.
7. **State preservation:** restart Worker не сбрасывает конфигурацию, bindings, Point Runtime, Alarm/Historian или логику станции. Core и локальные контроллеры продолжают работать автономно.
8. **Data validity:** после восстановления сначала handshake/identity и валидный read; только затем возвращать GOOD. Старые значения не выдаются за свежие; timestamp источника/приёма раздельны.
9. **No unsafe replay:** полевые команды не повторяются после неопределённого результата. В текущем read-only профиле разрешены только безопасные повторяемые чтения.
10. **Shutdown/resource ownership:** stop/close ограничены по времени; неосвобождённый COM/socket/lock остаётся занятым в учёте. Второй Worker не запускается, пока старый процесс может владеть ресурсом.
11. **Station watchdog/HA:** перезапуск Worker не равен перезапуску станции. Станционный watchdog и HA/failover — отдельные уровни с журналированием, fencing и тестами split-brain.
12. **Acceptance:** обязательны device-isolation, cable-pull, broker/device outage, process-kill, stuck-read, IPC-stall, repeated restart, resource-lock, stale-generation, soak и физические испытания на целевых контроллерах.

Ни один watchdog или restart SCADA не заменяет локальные interlocks, безопасные состояния и автономную логику контроллера. Для критичных контуров безопасности отказ SCADA не должен отменять локальную защиту.


## 15. Удаление Rust protocol engine и перенос C Workers (DEV288)

Rust protocol engine не является частью допустимой runtime-архитектуры AVIC. В DEV288 удалены Cargo crate и его протокольные реализации:
- Rust Modbus TCP client и Rust Modbus benchmark;
- Rust BACnet/IP client;
- Rust KNXnet/IP client;
- универсальный Rust `avic-driver-worker`, который маршрутизировал Modbus/BACnet/KNX.

Общий supervisor остаётся Python `NativeDriverWorker`; он не реализует wire protocol. Полевая коммуникация выполняется отдельными C Worker.

Чтобы исключить ошибочную трактовку каталога, исходники C Workers и native probes перенесены из `rust/avic-communication-engine/` в `native-workers/`. Сохранены исходники и CMake targets:
- `native-workers/c-worker` — libmodbus TCP/RTU;
- `native-workers/bacnet-c-worker` — Steve Karg BACnet Stack;
- `native-workers/mqtt-c-worker` — Eclipse Paho MQTT C;
- BACnet Stack, Paho MQTT C и open62541 native probes.

GitHub Actions workflow обновлён на новые пути. Rust Cargo manifest и весь Rust crate source удалены. Это удаление не означает, что OPC UA или Siemens S7 уже являются готовыми драйверами: их C Worker acceptance остаётся отдельным обязательным этапом.


### DEV288 — удаление legacy Python/Rust field adapters

После перехода DriverManager на C Worker удалены прежние Python Modbus TCP, BACnet/IP и MQTT point adapters, смешанный Rust-named Modbus/BACnet/KNX point adapter и старый supervisor wrapper. Binding contracts теперь живут отдельно от transport implementation. Новый Modbus adapter принимает только Modbus TCP/RTU; BACnet C Worker и MQTT C Worker используют NativeDriverWorker; KNX/xknx остаётся отдельным разрешённым исключением.

Python Modbus TCP/BACnet/IP clients в `avic_core/network` пока остаются для существующих инженерных Discovery/diagnostic workflows. Они не должны становиться скрытым fallback в DriverManager. Их замена на native tooling выполняется отдельной задачей после инвентаризации API и сценариев Discovery.


## 16. Modbus RTU bus model (DEV289)

Для RS-485 физический serial port является общей эксклюзивной сущностью. Поэтому Modbus RTU не моделируется как отдельный Worker на каждый Unit ID. Один RTU DriverInstance представляет одну шину и удерживает один SerialPortLease; C Worker получает явный список разрешённых Unit ID. Каждая point binding может указать Unit ID, а отсутствие значения наследует default Unit ID шины. Adapter строит отдельные read batches для каждого Unit ID. C Worker проверяет allowlist и вызывает `modbus_set_slave` перед каждым чтением. Это исключает конкурирующее открытие COM-порта и сохраняет изоляцию отказа отдельного slave.
