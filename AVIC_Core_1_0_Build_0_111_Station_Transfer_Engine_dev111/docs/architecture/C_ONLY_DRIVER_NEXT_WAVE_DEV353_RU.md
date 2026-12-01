# AVIC — запуск следующей очереди C-only драйверов (DEV353)

Дата: 01.12.2026
Статус: инженерная очередь открыта; ни один пункт ниже не считается готовым runtime-драйвером.

## 1. Неизменяемые архитектурные ворота

- Каждый полевой и интеграционный протокол реализуется отдельным нативным C Worker process. Исключений Python/.NET/Rust для протокольной реализации нет.
- Rust Supervisor — единственный владелец запуска, остановки, рестарта, fencing и process containment C Workers.
- Python AVIC Core — control plane, каталог, binding/Point Runtime adapter и инженерный API; не содержит протокольный стек и не запускает legacy fallback.
- C Worker передаёт измерения и события только по утверждённому IPC/Data Plane контракту. Никакого прямого доступа к Core DB, Historian, Alarm Engine или FBD.
- C Worker не владеет дисковым WAL/spool. Долговременная доставка/буферизация принадлежит Rust Station Runtime согласно утверждённой архитектуре.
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
| 1 | bacnet-mstp | Steve Karg BACnet Stack, тот же pinned commit что BACnet/IP | C Worker + MS/TP datalink, token state machine, serial lease, read-only Who-Is/I-Am + ReadProperty | RS-485 timing, Windows/Linux serial, token recovery, реальный MSTP шлюз |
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
