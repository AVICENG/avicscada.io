# AVIC — запуск следующей очереди C-only драйверов (DEV353)

Дата: 01.12.2026
Статус: инженерная очередь открыта; ни один пункт ниже не считается готовым runtime-драйвером.

## 1. Неизменяемые архитектурные ворота

- Каждый полевой и интеграционный протокол реализуется отдельным нативным C Worker process. Исключений Python/.NET/Rust для протокольной реализации нет.
- Rust Supervisor — единственный владелец запуска, остановки, рестарта, fencing и process containment C Workers.
- Python AVIC Core — control plane, каталог, binding/Point Runtime adapter и инженерный API; не содержит протокольный стек и не запускает legacy fallback.
- C Worker передаёт измерения и события только по утверждённому IPC/Data Plane контракту. Никакого прямого доступа к Core DB, Historian, Alarm Engine или FBD.
- Ни один C Worker не владеет дисковым WAL/spool. Долговременная доставка/буферизация принадлежит Rust Station Runtime согласно утверждённой архитектуре.
- До отдельного Command Gateway все полевые операции остаются read-only. Reconnect не повторяет команды.
- Неизвестные manufacturer/model/firmware/units/quality не угадываются; discovery обязан сохранять source и confidence.
- Windows и Linux build/CI обязательны. Hardware acceptance — отдельный gate, не заменяется simulator.
- Каталог остаётся PLANNED, пока конкретный протокол не прошёл собственные gates. Наличие папки, probe или успешной компиляции не означает готовность.

## 2. Реестр уже начатых C Worker

| Driver ID | Текущая база | Что остаётся |
|---|---|---|
| modbus-tcp / modbus-rtu | libmodbus C Worker | расширенная negative/soak, Point Runtime parity, Windows COM и hardware |
| bacnet-ip | Steve Karg C Worker + прежняя интеграция | полный IPC lifecycle, typed polling/COV, RPM/segmentation, reconnect |
| knxnet-ip | C codec/tunneling worker | IPC/Data Plane, secure supervisor lifecycle, router/lease recovery, hardware |
| mqtt | Eclipse Paho MQTTAsync C Worker | MQTT 5, mTLS/SecretStore, persistent sessions, ACL/QoS hardening, durable ACK integration |
| snmp | C BER/GET foundation | UDP polling, GETNEXT/GETBULK, SNMPv3 USM authPriv, traps/informs, Data Plane |

Все пять строк выше остаются непроизводственными/частичными до прохождения перечисленных gates. Python KNX и MQTT runtime пути запрещены.

## 3. Запускаемые отсутствующие драйверы каталога

| Порядок | Driver ID | C engine / решение | Первый вертикальный срез | Блокирующий gate |
|---:|---|---|---|---|
| 1 | bacnet-mstp | Steve Karg BACnet Stack, pinned commit `45f9831996f1a17504a790da91a4113f2974595c` | DEV355 C Worker configuration foundation; отдельный собственный RS-485 HAL + Steve Karg MS/TP FSM предстоят | 1 ms service loop / ≤5 ms jitter, master/slave MAC, Windows/Linux serial recovery, token recovery, hardware |
| 2 | opc-ua-client | open62541 v1.4.21 (уже есть C probe) | C IPC Worker, secure endpoint selection, certificate/SecretStore reference, Browse paging, Read | certificate lifecycle, namespace URI remap, subscriptions/reconnect, server interoperability |
| 3 | mbus | libmbus, только wired EN 13757-2/-3 | C Worker, serial/TCP gateway, primary scan, secondary select, read-only records | pinned upstream/license/API audit, decoder golden vectors, приборы нескольких производителей |
| 4 | trend-ip | отдельный C vCNC/Trend protocol engine; BACnet не подменяет proprietary interface | захват и документирование подтверждённых кадров, затем read-only C codec | нет утверждённой спецификации/захвата и подтверждённого Trend hardware profile; ничего не угадывать |
| 5 | lonworks | C Worker; библиотека/интерфейс пока не утверждены | upstream/API/license audit и media/interface inventory | выбор поддерживаемого FTT/IP-852/USB interface и лицензий |
| 6 | opc-ua-server | open62541 C server API | отдельный C Worker, сначала ограниченный read-only namespace из разрешённых AVIC points | сертификаты, identity, ACL, namespace stability, interoperability/load |
| 7 | s7comm | строго pure-C engine; Snap7 C++ не принимается автоматически, libnodave beta не утверждён | отдельный C ABI/source/license/security audit; после выбора — read-only ISO-on-TCP | engine selection blocked; запрещено подменять Python/Rust или объявлять S7 готовым |
| 8 | opc-da-gateway | отдельный Windows C Worker через COM/DCOM C ABI | Windows-only isolated bridge prototype, read-only DA item browse/read | Windows service identity/ACL, DCOM hardening, 32/64-bit server matrix; Linux не заявлять |
| 9 | obix | C Worker; libcurl + libxml2 после pin/license audit | HTTPS client, XML bounds/parser hardening, read-only lobby/watch/read | version/profile interoperability, TLS/credentials, XML fuzzing |
| 10 | haystack | C Worker; libcurl + bounded JSON parser после audit | HTTPS Haystack API client, semantic tag import/export preview (без auto-write) | exact Haystack versions, auth, paging, semantic conflict policy |
| 11 | rest-api | C Worker; libcurl + bounded JSON parser | outbound HTTPS integration client, scoped auth references, rate limits, audit events | API schema/versioning, secret broker, SSRF controls, tenant/station scoping |

## 4. Правило параллельной разработки

Каждый драйвер получает собственный source root, pinned dependency record, CMake target, protocol unit tests, IPC lifecycle tests, negative/fuzz tests, Windows/Linux CI и русскую документацию. Общий C SDK можно переиспользовать, но протокольные состояния, очереди, sockets/serial handles и sequence domains не объединяются между драйверами.

Если upstream/library/hardware не позволяет пройти gate, фиксируется точная причина и драйвер остаётся PLANNED/BLOCKED. Не создавать фальшивый READY stub и не включать его в Driver Manager.

## 5. Следующая последовательность исполнения

1. BACnet MS/TP — повторное использование закреплённого Steve Karg source set с отдельным datalink build, не смешивать с BACnet/IP Worker runtime.
2. OPC UA Client — превратить существующий C probe в отдельный IPC Worker, сохранив security fail-closed и запрет SecurityPolicy None.
3. Wired M-Bus — сначала pin/API/license audit libmbus, затем framing/decoder C tests до serial transport.
4. Одновременно вести Trend/LonWorks/S7 discovery work packages; реализацию начинать только после подтверждённых спецификаций и допустимого engine.
5. После client/M-Bus foundations — OPC UA Server, oBIX, Haystack, REST и OPC DA изолированными C Workers.

DEV353 не меняет catalog lifecycle и не объявляет ни один новый драйвер operational.

## 6. Единый контрольный реестр: все C-драйверы открыты в разработке

**Правило статуса:** `ACTIVE_WORKSTREAM` означает, что по драйверу открыт обязательный инженерный work package и назначен следующий проверяемый шаг. Это НЕ означает `IMPLEMENTED`, `TESTED`, `ACCEPTED` или `OPERATIONAL`. Реализация/приёмка учитываются отдельными полями. Запрещено оставлять драйвер без строки в этом реестре.

| Driver ID | Workstream | Implementation status | Следующий обязательный шаг | Блокировка / условие |
|---|---|---|---|---|
| modbus-tcp | ACTIVE_WORKSTREAM | PARTIAL_C_FOUNDATION | Закрыть Windows/Linux serial/TCP parity, IPC lifecycle, fault/soak и hardware matrix | До acceptance не включать READY |
| modbus-rtu | ACTIVE_WORKSTREAM | PARTIAL_C_FOUNDATION | Проверить COM/tty ownership, serial timing, reconnect и bus contention | Отдельная RTU acceptance, не наследовать TCP результат |
| bacnet-ip | ACTIVE_WORKSTREAM | PARTIAL_C_FOUNDATION | Довести typed polling/COV, RPM/segmentation и Rust lifecycle/Data Plane | Не считать probe эквивалентом Worker |
| bacnet-mstp | ACTIVE_WORKSTREAM | PARTIAL_C_FOUNDATION | Добавлены отдельный C Worker target, RS-485/MAC/baud config validation и bounded MS/TP frame codec; MAC/FSM, serial HAL и Supervisor IPC ещё не реализованы | Нужны license approval для pinned FSM, собственный serial lifecycle + MS/TP FSM integration, Rust serial lease, Data Plane admission и hardware |
| knxnet-ip | ACTIVE_WORKSTREAM | PARTIAL_C_FOUNDATION | Продолжить IPC/Data Plane + Supervisor process identity/STOP-ACK + lease recovery | Не создавать второй KNX runtime; только существующий C Worker |
| mqtt | ACTIVE_WORKSTREAM | PARTIAL_C_FOUNDATION | Довести MQTT 5, TLS/mTLS через SecretStore reference, session/ACL/QoS и delivery ACK | Python adapter остаётся NON-EXECUTING |
| snmp | ACTIVE_WORKSTREAM | PARTIAL_C_FOUNDATION | Расширить GET foundation до GETNEXT/GETBULK, SNMPv3 authPriv, traps/informs | BER bounds/fuzz и Data Plane обязательны |
| opc-ua-client | ACTIVE_WORKSTREAM | C_PROBE_EXISTS_WORKER_NOT_IMPLEMENTED | Превратить существующий open62541 probe в отдельный IPC C Worker; secure endpoint + Browse/Read | SecurityPolicy None запрещён; cert lifecycle и namespace remap |
| mbus | ACTIVE_WORKSTREAM | NOT_IMPLEMENTED | Зафиксировать libmbus commit/API/license и создать golden frame corpus/decoder | Wired EN 13757-2/-3 scope; не заявлять wireless |
| trend-ip | ACTIVE_WORKSTREAM | BLOCKED_EVIDENCE | Открыть protocol evidence package: подтверждённые captures, controller/firmware matrix, packet annotations | Без реальных кадров/spec нельзя писать догадочный codec |
| lonworks | ACTIVE_WORKSTREAM | BLOCKED_INTERFACE_AUDIT | Составить поддерживаемую interface matrix и upstream/license/security audit | FTT/IP-852/USB не выбирать без подтверждения аппаратуры |
| opc-ua-server | ACTIVE_WORKSTREAM | NOT_IMPLEMENTED | Подготовить C server worker skeleton design и ограниченный read-only AVIC namespace contract | Сертификаты, ACL, identity, load/interoperability |
| s7comm | ACTIVE_WORKSTREAM | BLOCKED_ENGINE_AUDIT | Провести pure-C ABI/source/license/security audit кандидатов | Snap7 C++ не допускается как pure-C; неподтверждённый libnodave не утверждать |
| opc-da-gateway | ACTIVE_WORKSTREAM | NOT_IMPLEMENTED | Подготовить отдельный Windows C COM/DCOM worker package, service identity matrix | Windows-only; DCOM hardening, x86/x64 interoperability |
| obix | ACTIVE_WORKSTREAM | NOT_IMPLEMENTED | Закрепить libcurl/libxml2 версии и parser bounds; затем HTTPS read-only slice | XML fuzzing, TLS, profile compatibility |
| haystack | ACTIVE_WORKSTREAM | NOT_IMPLEMENTED | Закрепить Haystack API versions + bounded C JSON parser + paging contract | Auth, semantic conflicts, version compatibility |
| rest-api | ACTIVE_WORKSTREAM | NOT_IMPLEMENTED | Создать C integration worker contract: outbound HTTPS, schema, scoped auth refs, rate limits | SSRF, tenant/station scoping, audit, secret broker |

### 6.1. Обязательные правила контроля выполнения

1. В каждый момент все 17 строк должны иметь `ACTIVE_WORKSTREAM`; закрытие workstream возможно только отдельным решением, а не удалением строки.
2. Для каждого драйвера ведутся независимо: `SPECIFIED`, `IMPLEMENTED`, `TESTED`, `ACCEPTED`, `OPERATIONAL`. Нельзя переносить статус одного протокола на другой, даже при общей библиотеке.
3. Любой новый протокол получает отдельный C Worker target/process identity и собственные протокольные state machines. Общий SDK допустим только для непредметных IPC/diagnostic primitives.
4. При отсутствии hardware/spec работа остаётся ACTIVE как evidence/audit work package со статусом BLOCKED; запрещено подменять его фиктивным codec или mock READY.
5. Любой merge, меняющий driver catalog, worker roots или runtime ownership, обязан обновлять этот реестр и проходить Architecture Gate.
6. Порядок разработки — параллельные workstreams, а не последовательная постановка всех кроме одного на паузу. Реальные кодовые вертикальные срезы начинаются там, где source/spec/library evidence уже достаточно; заблокированные ветки выполняют свои audit/evidence deliverables.



## 7. DEV354 source audit — BACnet MS/TP и OPC UA Client

### BACnet MS/TP

Проверены текущие исходники `bacnet-stack-probe` и `bacnet-c-worker` на DEV353 head:

- Upstream Steve Karg stack закреплён на commit `45f9831996f1a17504a790da91a4113f2974595c`.
- В обоих существующих CMake проектах `BACDL_MSTP=OFF`; probe включает только BACnet/IP.
- Production BACnet/IP Worker в `src/main.c` после `dlenv_init()` требует `local_address.mac_len == 6`, что является IP-specific предположением и неприемлемо для MS/TP.
- Поэтому запрещено просто включить `BACDL_MSTP=ON` в текущем BACnet/IP target или переименовать probe в MS/TP Worker. Нужен отдельный target, собственный serial/datalink lifecycle, MAC/address validation, token state machine, timer servicing, bounded frame handling и supervisor serial lease.
- Следующий кодовый этап: собственный RS-485 HAL и timing service loop в уже созданном `native-workers/bacnet-mstp-c-worker/`, затем собственная datalink glue integration к Steve Karg MS/TP FSM. Конфигурационный foundation не является реализацией MS/TP протокола.

### OPC UA Client

- В `native-workers/opcua-native-probe/` уже закреплён open62541 `v1.4.21`, включено шифрование MBEDTLS, subscriptions и отключены upstream examples/tools.
- Существующий probe проверяет только разрешённые secure SecurityPolicy и запрещает `SecurityPolicy None`; проверяет endpoint authority/port и NodeId bounds; содержит Browse/Read probe logic.
- Это C probe, а не отдельный Rust-Supervisor-owned AVIC IPC Worker. Не включать его в каталог как operational.
- Следующий кодовый этап: выделить protocol client core от CLI probe, подключить единый Worker IPC/identity contract и bounded Browse paging/Read request path; credentials/certificates должны поступать только через SecretStore reference/approved handoff, не через произвольные CLI secrets.

Эти результаты — source audit, а не успешная сборка MS/TP или OPC UA Worker. Hardware acceptance и точные CI результаты не заявляются.


## 8. DEV355 — BACnet MS/TP C Worker: первый исполняемый foundation

Создан отдельный каталог:

`native-workers/bacnet-mstp-c-worker/`

Состав:
- `CMakeLists.txt` — самостоятельный C11 target, strict warnings и sanitizer option;
- `src/mstp_config.h/.c` — bounded serial path и fail-closed проверка конфигурации;
- `tests/test_mstp_config.c` — негативные/позитивные проверки MAC, Max_Master, Max_Info_Frames, baud rate, parity, stop/data bits, RS-485 direction mode и пути COM/tty;
- `src/main.c` — version probe; operational start намеренно закрыт с кодом 78, пока нет Supervisor IPC, serial lease и Station Runtime Data Plane admission;
- `.github/workflows/bacnet-mstp-c-worker-ci.yml` — Windows/Linux CMake build + CTest.

### 8.1. Upstream Steve Karg audit — критическое ограничение

Pinned upstream commit остаётся `45f9831996f1a17504a790da91a4113f2974595c`. Изучены `dlmstp.h`, `dlmstp.c`, `mstp.h`, upstream Linux и Windows port sources и CMake:

1. В Steve Karg MS/TP datalink `dlmstp_receive()` должен вызываться как минимум раз в 1 ms с jitter не более 5 ms. Это hard real-time scheduling constraint для отдельного protocol service loop; JSON, IPC и обработка больших payload не должны выполняться в этом loop.
2. Upstream Linux и Windows RS-485 port implementations содержат process-terminating `exit()` на ошибках открытия/инициализации serial port. Upstream Linux port также владеет внутренним pthread loop и блокирующим serial I/O.
3. Upstream Windows port имеет отдельные timing/response limitations (в комментариях указано forced Reply Postponed из-за невозможности выдержать timing в текущей реализации).
4. Поэтому нельзя без аудита включить `BACDL_MSTP=ON` и использовать штатный platform port как production AVIC transport: это нарушит требования восстановления serial device, предсказуемого STOP/ACK и единственного владельца process lifecycle.
5. AVIC должен использовать Steve Karg protocol state machine/core с собственным контролируемым RS-485 adaptation layer, без upstream port thread/process exit paths. Нужны отдельные Windows COM и Linux tty implementations, monotonic timers, bounded RX/TX queues и контролируемое close/reopen при USB disconnect.

**Текущий DEV355 не содержит протокольного MS/TP FSM, не открывает COM/tty и не заявляет BACnet discovery/read.** Это первый компилируемый конфигурационный foundation, а не operational driver. Следующая вертикаль: собственный RS-485 HAL и доказанный 1 ms service-loop scheduler; затем интеграция Steve Karg FSM и APDU path. Только после этого — Supervisor lifecycle/Data Plane admission.

### 8.2. Дополнительный license gate — Steve Karg MS/TP FSM

Проверка SPDX непосредственно в pinned upstream `src/bacnet/datalink/mstp.c` выявила file-level license:

`GPL-2.0-or-later WITH GCC-exception-2.0`

Это отличается от MIT SPDX в просмотренном `src/bacnet/datalink/dlmstp.c`. Нельзя переносить лицензионный статус одного файла на весь stack или считать, что pin проекта автоматически означает MIT для каждого source file.

До включения `mstp.c` в распространяемый AVIC binary обязательны:
- отдельная проверка лицензии именно этого файла и его зависимостей;
- письменное заключение о применимости GPL/GCC exception к коммерческому закрытому продукту и способу поставки;
- либо подтверждённое альтернативное разрешение правообладателя / совместимый источник реализации.

До закрытия license gate запрещено линковать или копировать `mstp.c` в AVIC Worker. Текущий DEV355 configuration foundation не включает upstream BACnet Stack и не содержит этот код. Это не юридическое заключение; вопрос должен быть подтверждён специалистом по лицензированию.

### 8.2. Архитектурные запреты

- Не включать upstream Linux/Windows `ports/*/dlmstp.c` / `rs485.c` в production AVIC Worker без замены их lifecycle/error paths.
- Не запускать второй protocol thread внутри Worker, который нельзя остановить/наблюдать через Worker lifecycle; если protocol service thread нужен, его join/termination и timing evidence должны принадлежать Worker process lifecycle и проходить STOP/ACK tests.
- Не использовать realtime priority как замену измерению jitter; проверять максимальный jitter под CPU/IPC load и поведение при пропуске deadline.
- Serial lease выдаёт и отзывает Rust Supervisor/Runtime согласно принятому ownership contract; конфигурационная проверка сама по себе lease не создаёт.


## 8.3. DEV416 — MS/TP bounded frame codec (без снятия license gate)

В отдельном C target добавлен независимый frame codec foundation:
- фиксированный буфер, maximum Data Length 501 octets;
- стандартные preamble/frame type/address/length fields;
- Header CRC-8 и Data CRC-16-CCITT;
- проверка CRC, source address, типа кадра, допустимых длины/поля данных;
- допускается только один optional trailing pad octet 0xFF;
- encode/decode без heap allocation;
- отдельные CTest round-trip и negative cases; Linux/Windows CI matrix подключена.
- incremental RX parser принимает произвольные serial byte chunks, bounded header/data, восстанавливается после CRC ошибок и поддерживает несколько кадров в одном stream; фиксированные буферы, без heap allocation.

Этот codec не использует mstp.c, dlmstp.c, upstream platform ports или другой код с неразрешённой file-level лицензией. Он не является заменой MAC/FSM и не снимает license gate для Steve Karg FSM.

**Оставшиеся обязательные слои:** Token Passing FSM и timing scheduler, RS-485 HAL для Windows COM/Linux tty, serial reconnect/containment, Supervisor SerialLease, IPC lifecycle и Worker Data Plane admission. MS/TP executable остаётся fail-closed (exit 78) и NOT OPERATIONAL.
