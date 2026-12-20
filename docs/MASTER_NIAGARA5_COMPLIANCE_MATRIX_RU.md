# Единая матрица соответствия Niagara 5 ↔ AVIC

**Обновление продуктовой линии:** 2026-12-20  
**Текущая интеграционная ветка:** `fix/niagara-web-pages-station-tree-validation-v2`  
**Текущий PR:** [#270 — Niagara Web Pages / Station Navigator integration](https://github.com/AVICENG/avicscada.io/pull/270)  
**Текущий exact HEAD:** `ca39cecab2d5ae20555d540d3c7bac91ad11ab14`  
**Статус exact-head CI на момент обновления:** 8 workflow runs обнаружены; Release Guard PASS, HTML Tree/BACnet/KNX jobs выполняются, остальные очереди/ожидают. Общий Linux/Windows PASS пока НЕ подтверждён.  
**Дерево репозитория:** 949 записей; Python source/package/config files не обнаружены.  
**Продуктовый статус:** DEVELOPMENT / NOT PRODUCTION ACCEPTED. Ни один протокол и ни одна эксплуатационная подсистема не получают ACCEPTED только по наличию кода или PR.

> **Важно о процентах ниже:** таблица драйверов и цифры, которые были посчитаны на 2026-12-12, относятся к историческому code slice PR #213 (`31afcee9...`). Это не подтверждённые проценты текущего HEAD #270. Не использовать их как текущую готовность продукта и не повышать их без нового exact-head аудита. До завершения текущего CI и вертикальных E2E проценты не пересчитываются.

## Текущие продуктовые release gates (2026-12-20)

| Подсистема | Что есть в продуктовой линии | Блокирующее условие выпуска |
|---|---|---|
| Workbench / Engineering Tree | HTML5 shell, Rust-backed Tree API, search/breadcrumbs, property sheets, runtime overlay, manager contracts | Production auth/session bootstrap, launcher, browser acceptance полного сценария |
| Engineering Core / API | Каноническая модель, transactional stores, scoped API, discovery inbox | Полный доверенный composition root и пользовательский CRUD lifecycle для всех объектов |
| Runtime Host / Supervisor | Worker lifecycle, identity, generation ledger, UDS/Named Pipe foundations | Standalone Host сейчас запускается с `driver_instance_provisioning=disabled`; production admission + mutual handshake + Station Runtime control composition не подключены |
| BACnet/IP | C Worker, discovery/read foundation, Rust lifecycle/data-plane foundation | Независимый simulator → C Worker → authenticated Station Runtime ingress → Point → HTML acceptance; RPM/COV/WriteProperty/quality gaps |
| BACnet Server / COV | Реализация содержится в отдельной ветке PR #278 | Не интегрирована в текущую продуктовую ветку; на PR #278 Windows Runtime CI падает в COV delivery store при atomic replace (Access denied) |
| BACnet MS/TP | Codec/FSM/HAL foundation | Operational Worker, Rust serial lease, Supervisor wiring, PTY/COM и RS-485 acceptance |
| Modbus TCP / RTU | Worker foundations и Rust protocol contracts | Нормативный Rust Worker путь и полный independent simulator read/write/readback E2E |
| KNXnet/IP | C Worker, transport and Data Plane SDK foundations | Admission telegram в настоящий Station Runtime, reconnect/quality/write E2E |
| SNMP | Rust manager/point contracts и отдельные codec/transport modules | Реальный acquisition path; ранее проверенный executable poll path оставался `not_ready` |
| FBD | Rust compiler/runtime foundation, Boolean и часть F64 | Signed Artifact activation, authenticated point input, full block library, command gateway output, Windows/Linux E2E |
| Pages / Graphics | Web Page model, immutable revisions/publication store | Полный visual editor, operator auth, bindings и production runtime publication |
| History / Trends | Point snapshot/store foundations | Полный History Manager, retention, trends UI/export, quality and recovery acceptance |
| Alarms / Events / Audit | Core/Audit foundations | Полный независимый Event Manager, alarm lifecycle/ack/shelving/routing и operator acceptance |
| Schedules / Calendars | Models/stores and separate import branches | Runtime execution, exceptions/time zones, manager UI and Station integration |
| Security / Licensing / Deployment | Security Core, RBAC and deployment foundations | Production session/trust bootstrap, offline licensing, signed activation/rollback and recovery acceptance |

Эта таблица — текущая карта release blockers, а не процентная оценка. Проценты по протоколам ниже сохранены как исторический benchmark и требуют полного пересчёта на актуальном exact HEAD.

Этот документ остаётся единым источником readiness для Niagara parity. Все работы BACnet, Modbus, SNMP, KNX, Workbench, FBD, History, Alarms, Schedules, Security, Licensing и Deployment должны обновлять его после фактической реализации и exact-head проверки. Старые DEV-аудиты — исторические свидетельства, а не замена текущей приёмки.

## Правила оценки

Каждый показатель оценивается только по проверенному коду, интеграции, тестам и эксплуатационной документации. План, TODO, архитектурная схема, заглушка или успешная компиляция сами по себе не получают credit за функциональную реализацию.

| Измерение | Вес |
|---|---:|
| Архитектура и контракт | 10% |
| Реализация в коде | 35% |
| Интеграция C Worker → Rust Supervisor → Station Runtime | 25% |
| Функциональные и регрессионные тесты | 20% |
| Документация и эксплуатация | 10% |
| **Итого** | **100%** |

Итог = сумма (оценка измерения × его вес). 100% разрешено ставить только после полной реализации, сквозной интеграции, функциональных/регрессионных тестов и эксплуатационной документации на Windows и Linux. Любая оценка ниже 100% означает NOT ACCEPTED.

## Benchmark: Niagara 5 и публичные источники Tridium

На публичной странице Tridium Niagara 5 указано «Coming in 2026» и «More information coming soon»; отдельные публичные руководства N5 по BACnet/Modbus/SNMP в ходе этого аудита не обнаружены. Поэтому нельзя честно утверждать, что каждое приведённое ниже поведение является специфичным именно для Niagara 5.

Для функционального benchmark используются доступные опубликованные материалы Tridium:
- [Официальная страница Niagara 5](https://www.tridium.com/us/en/Products/niagara/niagara5) — статус и публичная информация по N5.
- [Официальный Included Drivers list](https://www.tridium.com/content/dam/tridium/en/documents/document-lists/drivers/2024-0007-Niagara-Included-Drivers.pdf) — BACnet IP Client/Server, BACnet MS/TP, KNX IP, Modbus TCP Master/Slave, Modbus Async Master/Slave и SNMP, с различиями JACE/Supervisor.
- [Niagara Modbus Driver Guide, 25 March 2025](https://downloads.onesight.solutions/Tridium/Niagara%204%20Documents/docModbus.pdf) — руководство прямо указывает применимость к Niagara 4.9 и позднее. Описывает client/master и server/slave сети, TCP/serial/ASCII/RTU, TCP-to-serial gateway, поддерживаемые function codes, polling groups, byte/word order, exception handling и read/write diagnostics.
- [NiagaraAX BACnet Guide](https://www.cochranesupply.com/media/assets/product/documents/Tridium/docBacnet.pdf) — опубликованная базовая семантика BACnet discovery, client/server, per-port polling, ReadPropertyMultiple, COV/fallback polling, Status_Flags, priority arrays, schedules, trend logs и alarms.
- [Niagara SNMP V3 Driver Guide](https://downloads.onesight.solutions/Tridium/Niagara%204%20Documents/docNsnmp.pdf) — опубликованные возможности SNMP Manager/Agent, SNMPv1/v2/v3, MIB discovery/walk, requests и traps.

Эти руководства — документированный Tridium baseline для сравнения, а не утверждение о полном совпадении внутренней реализации N4/AX и N5. При получении официальных N5 driver manuals матрица должна быть уточнена.

## Текущая матрица

| Компонент | Архитектура | Код | Интеграция | Тесты | Документация | Готовность | Статус |
|---|---:|---:|---:|---:|---:|---:|---|
| BACnet/IP | 80% | 55% | 35% | 35% | 60% | **49.00%** | PARTIAL / NOT ACCEPTED |
| Modbus TCP | 85% | 55% | 40% | 40% | 60% | **51.75%** | PARTIAL / NOT ACCEPTED |
| Modbus RTU | 85% | 50% | 25% | 30% | 50% | **43.25%** | PARTIAL / NOT ACCEPTED |
| BACnet MS/TP | 50% | 5% | 0% | 15% | 40% | **13.75%** | CONFIG FOUNDATION / NOT OPERATIONAL |
| SNMP | 75% | 20% | 0% | 60% | 45% | **31.00%** | MODULES ONLY / NOT OPERATIONAL |
| KNXnet/IP | 65% | 35% | 0% | 30% | 45% | **29.25%** | PARTIAL / DATA-PLANE GAP |
| Rust Supervisor + Station Runtime | 90% | 65% | 45% | 60% | 55% | **60.50%** | FOUNDATION / NOT ACCEPTED |

Оценки — консервативный текущий инженерный срез по перечисленным ниже фактам. Они не означают, что соответствующий процент функций Niagara уже доступен конечному пользователю.

## Проверенные факты и открытые разрывы

### BACnet/IP — 49.00%

**Подтверждено в коде:**
- Who-Is/I-Am discovery с ограничением диапазона и размера результата, сбором Device Instance, Max APDU, segmentation, Vendor ID и обнаружением конфликтующих Device Instance.
- ReadProperty с корреляцией Invoke ID, адреса источника, Object Type/Instance, Property ID и Array Index.
- Обработка ACK, Error, Abort, Reject и TSM timeout.
- Декодирование typed application value и передача успешного чтения через BACnet telemetry publisher в Worker Data Plane.
- Отдельный BACnet/IP C Worker; BACnet MS/TP не включён в этот datalink.

**Не подтверждено / отсутствует:**
- ReadPropertyMultiple (RPM), COV subscription lifecycle, подтверждённое восстановление COV после reconnect, WriteProperty.
- Реальное чтение BACnet Status_Flags. В текущем telemetry path в publisher передаётся ноль, а batch quality выставляется GOOD; это не является фактической оценкой состояния BACnet-объекта.
- BACnet server-side Local Device/export objects, schedules, trend-log/history и alarm/event flows.
- Сквозной simulator exchange, который выполняет реальный C Worker read под Rust Supervisor и подтверждает admission конкретного значения в Station Runtime. Текущий CI проверяет сборку и Worker/Supervisor lifecycle, но не полноценный BACnet network read exchange.
- Полный набор segmentation, BBMD/Foreign Device, load, reconnect и late-response acceptance.

**Следующий gate:** реальный BACnet/IP simulator E2E через Supervisor и Runtime; затем RPM, COV/recovery, отдельная модель communication quality и object Status_Flags.

### Modbus TCP — 51.75%

**Подтверждено в коде:**
- Отдельный TCP executable и compile-time транспортная граница.
- Чтение FC01/02/03/04 через libmodbus.
- Проверка endpoint, Unit ID, timeout, function, address/count и диапазонов.
- Сопоставление считанных значений с point bindings и передача одного read как atomic telemetry batch в Runtime.
- Deterministic TCP simulator с тестовыми holding registers и coil.

**Не подтверждено / отсутствует:**
- FC05/06/07/15/16/20/21 и безопасный write path. Запись отключена; её нельзя включать в обход Rust Command Engine. FC23 не указан в опубликованной таблице function codes Tridium guide и остаётся дополнительным AVIC enhancement target, а не подтверждённым требованием Niagara parity.
- Modbus server/slave mode, TCP-to-serial gateway, Modbus ASCII и соответствующие конфигурационные модели, которые описаны в Tridium Modbus Guide.
- Автоматический polling scheduler с Fast/Normal/Slow, группировкой запросов, приоритетами и load accounting; Niagara документирует device poll config и last-success/last-failure/error diagnostics.
- Реальный тест, в котором скомпилированный Modbus TCP Worker читает simulator и доставляет значение в Station Runtime под Supervisor. Наличие simulator и проверка его bind/serve не равны такому тесту.
- Структурированная диагностика Modbus exception code отдельно от транспортной ошибки; сейчас ошибки чтения сводятся к errno-сообщению, а transport закрывается на общем failure path.

**Следующий gate:** worker-to-simulator functional E2E, MBAP transaction/exception/timeout/reconnect tests; затем Command Engine mediated writes и FC23.

### Modbus RTU — 43.25%

**Подтверждено в коде:**
- Отдельный RTU executable.
- FC01/02/03/04 read-only, CRC16, проверка Unit ID/function/byte count, exception frame detection.
- Унаследованный serial handle; Worker не открывает физический порт по произвольному пути.
- Межкадровая пауза t3.5 и управляемое RTS направление.
- Linux PTY test выполняет один реальный FC03 request/response и проверяет CRC/значение.

**Не подтверждено / отсутствует:**
- Полный Windows virtual-COM request/response acceptance. Текущий Windows test подтверждает отказ при отсутствии унаследованного handle, а не физический RTU exchange.
- Единый absolute deadline на всю транзакцию: отдельные write/drain/read участки имеют собственные timeout окна.
- Проверка inter-character t1.5 gap и более полная матрица framing/noise/CRC/late-response.
- FC05/06/15/16/23 и безопасный command path; запись отключена до Rust Command Engine.
- Hardware acceptance на RS-485 адаптерах, включая polarity/RTS timing и unplug/replug.

**Следующий gate:** unified transaction deadline, RTU timing/fault suite на Linux PTY и Windows virtual COM, затем physical RS-485 acceptance.

### BACnet MS/TP — 13.75%

**Подтверждено:** отдельный target и pinned BACnet Stack/configuration foundation.

**Критический разрыв:** текущий `src/main.c` не является operational Worker: обычный запуск завершается fail-closed; нет рабочего token/service loop, Poll For Master, Reply To Poll For Master, RS-485 lifecycle, Rust serial lease, Supervisor IPC и Runtime telemetry ingress. Тест, ожидающий fail-closed exit, не является тестом работающего MS/TP драйвера.

**Следующий gate:** отдельная полноценная реализация MS/TP C Worker с bounded token/FSM loop, RS-485 HAL, Rust-owned serial lease, Supervisor lifecycle и прямым Data Plane ingress; затем virtual COM/PTY и hardware acceptance.

### SNMP — 31.00%

**Подтверждено в отдельных модулях:**
- SNMPv2c GET BER encoder и single-varbind response decoder.
- UDP transport с deadline, peer validation, bounded datagram handling и native error classification.
- Отдельные request-ID, retry, retry-gate, poll-queue и c-ares resolver modules с unit tests/sanitizer coverage.

**Критический разрыв:** исполняемый `main.c` на `poll` возвращает `not_ready`. CMake Worker executable линкует BER codec и UDP transport, но не связывает poll queue/request-ID/retry/resolver modules в рабочий acquisition path. Нет SNMP Worker Data Plane publisher и подтверждённого C Worker → Rust Supervisor → Station Runtime telemetry cycle.

**Не реализовано в подтверждённом рабочем Worker:** GETNEXT, GETBULK, SET, SNMPv3 security, traps/informs, multi-varbind polling, SecretStore credential delivery, SNMP Agent/server mode и recovery end-to-end. Tridium's SNMP V3 Guide describes Manager and Agent roles, v1/v2/v3, MIB walk and trap handling.

**Закрыто на текущем HEAD:** Rust WorkerRegistry provisioning для SNMP с OID → point manifest, runtime allowlist, проверкой OID и duplicate OID/point ID; secret-like поля запрещены в обычном JSON configure envelope. Linux Rust tests подтверждают эти проверки.

**Остаётся следующим gate:** (1) отдельный credential handoff, привязанный к Worker/DriverInstance/Artifact Generation и не передающий secret в обычный JSON configure envelope; (2) подключение общего Worker Data Plane SDK в SNMP CMake и telemetry publisher; (3) реальный SNMPv2c GET simulator E2E до Station Runtime. После этого GETNEXT/BULK, SNMPv3 и traps/informs отдельными вертикальными срезами.

### KNXnet/IP — 29.25%

**Подтверждено в коде и текущих проверках:**
- Отдельный C Worker с routing/tunneling modes, KNXnet/IP codec, cEMI decode, group-address binding и DPT decoding для 1.001, 5.001, 9.001 и 14.000.
- KNX CMake подключает общий `worker-data-plane-v1` SDK. Для привязанных точек C publisher формирует `TELEMETRY_BATCH`, передаёт его напрямую по Linux UDS / Windows Named Pipe, использует sequence + correlation ID, bounded retry и проверяет ACK/NACK, Worker ID и Station Generation.
- Rust WorkerRegistry принимает KNX manifest `group_address + dpt + point_id`, проверяет поддерживаемые DPT, уникальность group address / point ID и generation-fenced Data Plane descriptor. Host Control распознаёт отдельный `KnxNetIp` protocol identity и staged-start для `knxnet-ip`.
- C Worker передаёт GOOD для корректных значений и BAD + null для привязанной точки при ошибке DPT decode; Rust Worker Payload Decoder явно отображает BAD в PointQuality::Bad. Непривязанные адреса и APCI без значения не публикуются.
- Неудачная повторная конфигурация очищает старый профиль; tunneling TPDU копируется в память transport object, а не возвращается указателем на локальный datagram buffer.
- Добавлен cross-platform KNX tunneling gateway simulator E2E: Windows UCRT64 и Linux проходят CONNECT, cEMI/TPDU lifetime после возврата из poll и stack clobber, duplicate sequence ACK без повторной публикации, discard out-of-order sequence без ACK и штатный DISCONNECT.
- Exact-HEAD KNX CI на `5c8222f2` прошёл: Windows UCRT64 7/7 CTest; Linux 8/8 CTest; Linux ASan + UBSan 8/8 CTest. В обоих OS CTest включён tunneling simulator E2E; Linux наборы также включают UDS publisher E2E.

**Критический разрыв:** оба E2E пока не подтверждают admission реального KNX telegram в настоящий Rust Station Runtime: UDS publisher E2E использует тестовый ingress stub, tunneling simulator проверяет KNX UDP/cEMI transport. Отдельный routing simulator → Rust Station Runtime E2E отсутствует. DPT coverage ограничен четырьмя типами; исходная временная метка KNX telegram неизвестна и передаётся как null. BAD quality передаётся для ошибок декодирования, но COMM_LOST / UNCERTAIN transitions при разрыве и восстановлении tunneling ещё не подключены. Write path остаётся закрытым с `COMMAND_PATH_NOT_CONNECTED` до интеграции Rust Command Engine.

**Следующий gate:** (1) KNX routing и tunneling simulator E2E до admission конкретной точки в Rust Station Runtime; (2) тесты malformed cEMI, peer spoofing/endpoint validation, duplicate/out-of-order sequence, disconnect/reconnect, retry exhaustion и COMM_LOST → UNCERTAIN → GOOD quality transitions; (3) расширение DPT coverage с типизированными границами/ошибками; (4) только после этого KNX write path через Rust Command Engine, строго LEASE → ARB → VALID и с отдельным физическим readback. Процент готовности остаётся 29.25%, пока этот gate не принят.

### Rust Supervisor + Station Runtime — 60.50%

**Подтверждено в коде и тестах:** отдельные Rust Engineering Core/API/Host/Runtime/Security crates; lifecycle, identity, generation/epoch fencing, Worker admission, bounded ingress, Runtime point publication, FBD scheduler и Windows Named Pipe/Linux UDS paths. На exact code HEAD `52bd7f68` все 10 Rust Supervisor jobs прошли на Linux и Windows, включая cargo fmt, tests и Clippy.

**Открыто:** успешные unit/integration suites не заменяют production deployment acceptance и полный сквозной протокольный data plane для каждого Worker. Нужны реальные сценарии provisioning → Worker READY → protocol exchange → Data Plane → Station Runtime, а также recovery/fencing под отказами.

**Дополнительно подтверждённый разрыв на HEAD `52bd7f68`:** Engineering API содержит station-scoped Supervisor inventory endpoint, а Engineering Host — проверку Host Control v1 и регистрации Linux UDS / Windows Named Pipe; HTML Tree отображает lifecycle, PID, generation, restart count и session attachment. Однако исполняемый `avic-runtime-host` явно запускается с `driver_instance_provisioning=disabled`; production bootstrap, который регистрирует точные Installation/Project/Application/Station IDs в Engineering Host, не подтверждён. Поэтому этот UI/API путь пока нельзя считать действующим production provisioning или полноценной видимостью запущенных драйверов.

**Уточнение после разбора startup/dependency wiring:** `avic-runtime-host` вызывает только `HostControlRuntime::start_production(...)`, а не `start_production_with_provisioning(...)`. В `HostControlProvisioningDeps` обязательны TrustedManifestResolver, DriverAdmissionAuthority, SessionHandshakeAuthority, DataPlaneEndpointManager и StationRuntimeControlClient. Файловый manifest resolver и platform endpoint adapters имеют реализацию; но найденные `Admission`, `Resolver`, `RejectingHandshakeAuthority`, `RealRuntimeHandshakeAuthority` и tracing реализации расположены в test module. Production concrete admission authority и криптографический Host↔Station handshake authority в проверенных файлах не найдены. Следовательно, нельзя просто переключить вызов на `start_production_with_provisioning`: это потребовало бы подменить security-critical зависимости тестовыми. Следующий кодовый gate — реализовать и протестировать production admission evidence source + service-pinned handshake/SecretStore integration, затем собрать platform-specific endpoint manager и Station Runtime control client в доверенном service composition root. До этого provisioning должен оставаться fail-closed.

**Следующий gate:** сквозные BACnet/Modbus/SNMP/KNX сценарии с реальным обменом и подтверждением публикации конкретных значений в Station Runtime; отдельно проверить deployment activation, recovery и generation fencing при отказах.

## CI evidence — текущий срез

На exact code HEAD `52bd7f68` все **10/10 workflow runs и 27/27 jobs завершились success**:
- Общий `cargo fmt --all -- --check` прошёл на Linux и Windows; Rust tests и Clippy прошли на обеих платформах.
- Rust Supervisor: все 10 Linux/Windows jobs прошли, включая Engineering Host, Engineering Core, Engineering API, Security Core и Runtime.
- Rust Runtime: 549 тестов Linux и 535 тестов Windows прошли; регрессионный тест `durable_epoch_excludes_parallel_supervisors_and_fences_restarted_processes` проходит на обеих ОС. Durable epoch lock теперь явно освобождается при Drop после остановки/reap Worker.
- BACnet/IP: Linux и Windows прошли сборку Worker, codec tests и проверку Worker под Rust Supervisor; это не подтверждает полноценный BACnet ReadProperty exchange с admission конкретного значения в Station Runtime.
- Modbus TCP + RTU: Linux и Windows прошли сборку executables, CTest acceptance, staged-start Worker build и fault-injection rollback tests; это не является Modbus simulator read E2E до Station Runtime.
- BACnet MS/TP: Linux и Windows foundation CI прошли.
- SNMP: Linux, Windows UCRT64 и ASan + UBSan прошли. Это подтверждает сборку/модульные тесты, но не меняет факт: executable `poll` отвечает `not_ready`, SNMP Worker Data Plane publisher и telemetry cycle отсутствуют.
- KNX: Windows UCRT64 7/7 CTest; Linux 8/8 CTest и Linux ASan + UBSan 8/8. Оба OS набора включают KNX tunneling gateway simulator E2E; Linux также включает UDS publisher E2E. Admission в настоящий Station Runtime пока не доказан.
- Общий Worker Data Plane SDK: Linux, Windows и ASan + UBSan прошли.
- HTML5 Engineering Tree, Architecture Gate и Rust-only Release Guard прошли.

Зелёный CI подтверждает exact-HEAD сборку и перечисленные тестовые сценарии, но не отменяет функциональные ограничения в матрице: SNMP всё ещё не выполняет acquisition; ни один перечисленный протокол не получает ACCEPTED без полного end-to-end admission и эксплуатационной приёмки.

## Python removal evidence

На exact code HEAD `5c8222f299c815c0d361f71a63b17fb0ff094620` проверены все **833 tracked files**:
- `.py`, `.pyc`, `.pyd`: 0;
- `pyproject.toml`, `requirements*.txt`, `setup.py`, `setup.cfg`, `tox.ini`, `pytest.ini`: 0;
- `.whl` и Python package archives: 0;
- ZIP/TAR release archives в repository tree: 0.

Это подтверждает удаление Python исходников и Python packaging manifests из текущего Git tree данной ветки. Release Guard дополнительно проверяет staging directory. Не следует путать это с утверждением, что любая внешняя dev-машина или сторонний CI runner не использует Python вне AVIC deliverable.

## Обязательные общие правила

1. C Worker выполняет только protocol I/O; единственный владелец process lifecycle — Rust Supervisor.
2. Control Plane и Data Plane разделены. Supervisor не является hot telemetry proxy.
3. Телеметрия идёт напрямую C Worker → Rust Station Runtime по общему authenticated Worker Data Plane v1.
4. Любой write идёт только через Rust Command Gateway/Engine: LEASE → ARB → VALID; ACK/NACK не подменяет физический readback.
5. Generation/Epoch/Session/sequence fencing обязательны; stale responses не могут мутировать актуальные points.
6. Ни один driver не получает ACCEPTED из-за наличия исходника, CMake target, unit tests или simulator startup.
7. Изменения BACnet, Modbus, SNMP, KNX и Supervisor обязаны обновлять эту матрицу на каждом затронутом HEAD.


## Обязательный двунаправленный acceptance gate BACnet / Modbus

**Статус на текущем HEAD:** REQUIREMENT RECORDED / E2E NOT IMPLEMENTED / PHYSICAL WRITE DISABLED. Этот раздел задаёт обязательный критерий; он не является свидетельством уже работающего write path и не повышает readiness.

Каждый из BACnet/IP, Modbus TCP и Modbus RTU должен пройти отдельный полный round-trip с независимым simulator state:

1. **Device → AVIC (read):** simulator хранит исходное значение; реальный C Worker выполняет протокольный read; Rust Supervisor подтверждает доверенную Worker session; Worker Data Plane доставляет sample непосредственно в Station Runtime; Runtime принимает его с правильными Point ID, Source ID, Generation, sequence, timestamp и Quality; Rust API и HTML Tree показывают именно принятое значение и качество.
2. **AVIC → Device (write):** оператор изменяет writable point в HTML; Rust Command Engine выполняет LEASE → ARB → VALID; typed command направляется по отдельному authenticated command lane нужному C Worker; Worker проверяет session/generation/manifest binding и выполняет разрешённую протокольную запись. Никакого прямого browser/API → Worker или Supervisor hot-path dispatch.
3. **Device → AVIC (readback):** после DEVICE_ACK выполняется новое независимое чтение из simulator/device. Только sample с sequence новее последнего принятого до dispatch, верными Source ID/Generation, допустимыми Quality/Freshness и совпадающим typed value переводит команду в READBACK_CONFIRMED. Иначе — READBACK_MISMATCH, OUTCOME_UNKNOWN или соответствующее fail-closed состояние.
4. **UI evidence:** HTML показывает requested value, command state, DEVICE_ACK/NACK, отдельное readback value, readback quality и время; визуально не смешивает ACK с подтверждённым состоянием оборудования.

### Обязательные положительные и отрицательные сценарии

- Read начального значения из simulator и отображение в HTML Tree.
- Write нового значения из HTML через Rust Command Engine и изменение независимого состояния simulator.
- Readback отдельной транзакцией; доказательство, что значение пришло из simulator, а не из локального UI echo, кэша или command ACK.
- DEVICE_NACK / Modbus exception / BACnet Error, Abort или Reject: команда не становится READBACK_CONFIRMED.
- Write ACK без изменения значения устройства: READBACK_MISMATCH после deadline.
- Потеря ответа после потенциального dispatch: OUTCOME_UNKNOWN; никакого слепого автоматического повтора.
- Expired/revoked lease, неверный scope, плохое или stale quality, interlock false, generation/epoch mismatch: dispatch не происходит, состояние устройства не меняется.
- Повторный, устаревший или чужой Source ID / Generation sample не подтверждает команду.
- Disconnect/reconnect: качество COMM_LOST/STALE и recovery проверяются отдельно; старый sample не подтверждает новую команду.
- Для Modbus проверить FC05/06/15/16 по типу coil/register, Unit ID, address, range и endian/scaling; для BACnet проверить WriteProperty object/property/index/datatype и priority/relinquish semantics.

### Условия зачёта

- Отдельный CTest/integration suite для BACnet и Modbus; запуск в Linux и Windows, где поддержан соответствующий transport simulator.
- Тесты должны запускать именно собранный C Worker и реальный Rust Station Runtime ingress/Command Engine, а не тестовый ingress stub.
- Simulator хранит состояние устройства отдельно от AVIC и предоставляет независимое наблюдение после write.
- Сохраняются артефакты теста: requested value, protocol transaction/result, DEVICE_ACK/NACK, readback sample sequence/value/quality, итоговый command state.
- До полного прохождения gate физическая запись остаётся отключённой (SIMULATION_ONLY / fail-closed). Наличие UI-кнопки или тестового simulator write не разрешает production write.
- Readiness BACnet/Modbus увеличивается только после exact-HEAD CI и доказанного round-trip; этот документ сам по себе не меняет проценты.


## HTML5 Workbench — Navigator и главное меню (2026-12-13)

**Кодовый evidence:** `AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/avic_core/ui/static/index.html`, commit `6442cfdab66ee1aafabc05feca50296475cd9f40` на ветке `work/niagara-workbench-html5`.

**Подтверждено в изменённом HTML/JavaScript:**
- Сохранение ширины левого Navigator pane в пользовательских настройках; изменение ширины мышью с ограничением 220–460 px и двойным щелчком для возврата к 270 px.
- Фильтр по фактическим строкам дерева; при совпадении раскрываются родительские ветви, при очистке восстанавливается состояние свёрнутости.
- Клавиатурная навигация главного меню: открытие через ArrowDown/Enter/Space, переход по пунктам ArrowUp/ArrowDown, Home/End, закрытие Escape с возвратом фокуса на trigger.
- Существующие menu actions и загрузка Project → Station → Network → Protocol Channel → Device → Point из `/api/engineering/tree` сохранены.

**Граница проверки:** выполнены статические проверки наличия новых элементов и обработчиков в содержимом файла. Для этого commit GitHub Actions push workflow runs не вернул; браузерная проверка, accessibility audit и end-to-end test не подтверждены. Поэтому readiness Workbench не повышается и процент не назначается. Следующий gate — browser smoke tests на Linux/Windows viewport, tree filtering/restore, pointer resize/persistence, keyboard-only menu flow, menu action routing и regression по загрузке дерева.


## Station History / Schedule — новый отдельный compliance GAP (PR #270)

**Добавлено в Engineering Core, но ещё не готово для эксплуатационной оценки:**
- Rust configuration contracts `StationServicesDocument`, `HistoryConfig`, `ScheduleConfig`.
- История ссылается на канонический Point ID; задаёт OnChange/Periodic sampling и Forever/MaxRecords/MaxAge retention.
- Расписание ссылается на writable Point IDs, задаёт IANA timezone и weekly periods; валидатор проверяет weekday/time boundaries, overlap и совместимость scalar-типа значения с каждым target Point.
- Decimal значения представлены coefficient/scale без binary floating-point.

**Не засчитывается как реализованная Niagara History/Schedule функция:**
- Отдельный service document пока не интегрирован в Station durable aggregate/store и не появляется в Navigator/Inspector.
- Нет History acquisition engine, WAL/archive/index/query/export, sampling runtime, retention executor и recovery tests.
- Нет Schedule evaluator, timezone database resolution, exception/calendar model, DST tests, runtime command dispatch/readback и fail-closed AVIC RBAC.
- BACnet History Import / Schedule Import-Export manager bindings ещё не подключены к этим service resources.

**Статус:** CONFIGURATION CONTRACT FOUNDATION ONLY / NOT OPERATIONAL. Readiness для BACnet и Rust Station Runtime не повышается. Следующий gate: transactional persistence + tree projection + typed Niagara manager mapping, затем runtime vertical slice и simulator E2E.


## Station History / Schedule — транзакционная интеграция (PR #270)

**Подтверждено в коде на текущем PR HEAD:**
- `EngineeringConfigurationSnapshot` включает Station-scoped `StationServicesDocument` с точной областью Project/Application/Station.
- `TransactionalEngineeringStore` сериализует сервисный документ как отдельный типизированный manifest resource `station-services.*`; ресурс входит в ту же неизменяемую manifest generation, что Project, Station, Points, FBD bindings и driver profiles.
- На commit и load повторно выполняется валидация сервисов относительно соответствующего canonical Station document и Point IDs.
- `save_station_services` использует два CAS уровня: ожидаемое engineering generation и ожидаемую revision service document. Устаревший generation или service revision не может перезаписать более новую конфигурацию.
- Добавлены тесты на commit/reopen, resource presence, update revision, stale-generation rejection и fail-closed rejection неизвестной History Point reference.

**Ограничение:** это transactional configuration persistence, а не работающий Niagara History/Schedule runtime. Acquisition, WAL/archive/query, retention execution, schedule evaluator, timezone/DST engine, exception calendars, Command Engine dispatch/readback, AVIC RBAC и Navigator/Inspector projection остаются GAP. Readiness протоколов и Station Runtime не повышается без exact-HEAD CI и runtime acceptance.
