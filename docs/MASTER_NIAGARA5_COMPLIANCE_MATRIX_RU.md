# Единая матрица соответствия Niagara 5 ↔ AVIC

**Дата аудита:** 2026-12-12
**Кодовый срез:** `31afcee9d457b56439071465641dd09a3d37b93f` (интеграционная ветка PR #213; 839 файлов, 6 Cargo manifests, 0 типовых Python-артефактов)
**HEAD с подтверждённым CI:** `31afcee9d457b56439071465641dd09a3d37b93f` — 11 workflow runs, 28/28 jobs успешно; 10 уникальных workflow. Это подтверждает CI gates, но не end-to-end приёмку физических драйверов.
**PR:** [#213](https://github.com/AVICENG/avicscada.io/pull/213)
**Статус:** рабочая evidence-based оценка; ни один перечисленный драйвер не ACCEPTED.

Этот документ — единый источник readiness для протокольного фундамента AVIC. Все новые работы по BACnet, Modbus, SNMP, KNX и Rust Supervisor/Station Runtime должны обновлять эту матрицу. Старые DEV-аудиты являются историческими доказательствами, но не заменяют текущую оценку.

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



## Workbench / HTML5 Engineering UI — Niagara 5 benchmark

### Публично подтверждённые требования именно Niagara 5

Используются только источники Tridium, прямо относящиеся к Niagara 5:

- Niagara 5 FAQ (Tridium, updated 2025-10-27): Niagara 5 сохраняет обе UI-платформы — Workbench (bajaui) и HTML (bajaux); заявлены обновлённые темы и новые возможности. В том же FAQ сказано о новой навигации и компоновке, новых светлой и тёмной темах. Px migration может влиять на выравнивание виджетов и подписей.
  https://pages1.tridium.com/rs/808-SGM-271/images/N5-FAQ.pdf
- Niagara 5 Features Timeline (Tridium): Workbench UI/UX enhancements including Dark Mode; remote Niagara access directly through Workbench; Remote Software Management; Java 25 foundation; mandatory software-module and program-code signing.
  https://www.tridium.com/us/en/Learn/about-us/niagara-timeline
- Niagara 5 product page (Tridium): mixed-version architecture and support for a Niagara 5 Supervisor connected to AX, N4 and N5 stations.
  https://www.tridium.com/us/en/Products/niagara/niagara5
- Tridium Niagara Summit 2026 agenda: public session dedicated to new Niagara 5 Theme APIs.
  https://www.tridium.com/us/en/niagarasummit/agenda/developer-day/dd6

**Ограничение источников:** публичные материалы подтверждают платформу, обновлённую навигацию/компоновку и темы, но не раскрывают полный точный состав меню, расположение каждой панели и все экраны N5 Workbench. Niagara 4 manuals не используются как доказательство точной Niagara 5 визуальной структуры. До получения прямых N5 reference captures нельзя закрывать visual parity.

### AVIC — подтверждённый кодовый срез

Источник: PR #263, branch `feat/workbench-shell-rust-only-base`, base Rust-only PR #213.

Подтверждено в коде:
- Rust Engineering API обслуживает HTML Workbench по authenticated route `GET /workbench`.
- Основной экран содержит верхнюю навигацию, Project ID/toolbar, левый Navigator, центральную рабочую область, вкладки и нижние Inspector / Watch / Journal.
- Поддержаны RU/EN, tree search, выбор/раскрытие узлов, context menu (right-click и ⋯), resize левой и нижней панелей.
- Network Manager и Driver Manager читают данные через Rust Engineering API; Discover запускается из контекстного меню Driver.
- Runtime Watch запрашивает read-only Runtime snapshot и отображает качество/Generation/timestamps; отсутствие станции или Runtime явно показывается.
- Поверхности меню, полей, панелей, таблиц и карточек приведены к прямоугольной геометрии по отдельному требованию AVIC; круглые индикаторы состояния сохранены.
- Exact branch tree содержит 0 Python source/bytecode/package artifacts.

Открытые разрывы:
- Верхние группы `Проект / Станция / FBD / Мнемосхемы / Аварии / Тренды / Расписания / Сервисы` — собственная навигация AVIC; её эквивалентность Niagara 5 не доказана.
- FBD, Graphics, Alarms, History, Schedules и Services в этом shell slice показывают явно обозначенное workspace placeholder; полноценные редакторы/консоли не реализованы этим PR.
- Login/session provisioning и полная operator/admin RBAC acceptance не доказываются одним Workbench route.
- Нет прямого сравнения с полным набором N5 screenshots; точная геометрия, меню, навигационные режимы и набор views остаются open.
- Browser smoke проверяет реальный HTML asset в Chromium и делает screenshot, но не заменяет E2E с запущенным Rust Host, durable login, реальным Station Runtime и устройствами.

### Readiness

| Измерение | Оценка | Основание |
|---|---:|---|
| Архитектура и контракт | 70% | Authenticated Rust API boundary, trusted principal, read-only tree/runtime scope; full login/session acceptance and exact N5 mapping remain open |
| Реализация в коде | 30% | Workbench shell, tree, inspector/watch/journal, Network/Driver Manager read views; several main views are placeholders |
| Интеграция C Worker → Rust Supervisor → Station Runtime | 25% | Runtime snapshot and driver/discovery API integration exist; full device-to-visible-point acceptance through this Workbench remains open |
| Функциональные и регрессионные тесты | 50% | Linux/Windows fmt/test/clippy for API/Host/workspace; authenticated route test and Chromium shell smoke; no full browser-to-live-runtime acceptance |
| Документация и эксплуатация | 30% | PR evidence and this matrix section; detailed Niagara 5 UI reference set and operator guide absent |
| **Workbench shell readiness** | **36.75%** | Weighted by the matrix formula above; NOT ACCEPTED |

**Niagara 5 exact UI/UX parity:** **0% confirmed** at this audit point. This is an evidence status, not a claim that no UI code exists: no complete official Niagara 5 screen/menu reference set was available to verify exact equivalence.

**Status:** HTML/Rust shell implemented; cross-platform Rust CI and Chromium smoke are evidence for this code slice; detailed Niagara 5 visual parity, full editors, authentication/RBAC end-to-end, and live device/runtime acceptance remain open. No merge or production acceptance is implied.


## Полная функциональная матрица Niagara 5 ↔ AVIC — coverage gate

Этот раздел расширяет единую матрицу с уровня протоколов и Workbench shell на весь инженерный продукт. Он не создаёт вторую матрицу. Оценка в колонке «Подтверждено в текущем Workbench PR» относится строго к PR #263 и не подменяет аудит базовой Rust-линии PR #213.

Правило: 100% ставится только после функционального сценария, интеграционного теста и подтверждения на поддерживаемых ОС/целевых runtime. «0% подтверждено» означает отсутствие доказательства в текущем Workbench PR, а не утверждение, что соответствующего кода нигде в Rust-only base нет. Такие области требуют отдельной инвентаризации PR #213 и связанных driver PR до изменения общей оценки.

| Функциональная область Niagara 5 | Требуемый AVIC результат / acceptance | Подтверждено в PR #263 | Текущий статус |
|---|---|---:|---|
| Workbench shell | Единая инженерная среда, рабочие области, панели, вкладки, сохранение layout | 36.75% | PARTIAL; shell есть, N5 parity не подтверждён |
| Главное меню и навигация | Меню по функциям и контексту; команды доступны по типу объекта и правам | 0% | UNVERIFIED; текущие верхние вкладки AVIC не доказаны как N5-equivalent |
| Navigator / engineering tree | Проекты, станции, платформы, сети, устройства, точки, сервисы; поиск, раскрытие, drag/drop, контекстные действия | 30% | PARTIAL; read tree и базовые действия есть, полный typed drag/drop acceptance отсутствует |
| Platform / Station management | Connect/disconnect, start/stop/restart, station health, platform services, безопасные lifecycle-команды | 0% | NOT ACCEPTED в Workbench; live Host acceptance отсутствует |
| Driver Manager / discovery | Каталог драйверов, создание сетей, discovery, принятие устройств, диагностика и свойства | 25% | PARTIAL; read views и Discover route есть, полный commissioning flow отсутствует |
| Point manager / point properties | Типизированные точки, facets, status/quality, writable/read-only, links, overrides и command state | 0% | NOT ACCEPTED в Workbench; live point editing/command UI отсутствует |
| FBD / Wire Sheet | Палитра блоков, canvas, typed ports, wires, validation, compile, runtime state, diagnostics | 0% | PLACEHOLDER в PR #263 |
| Graphics / Px-equivalent | Редактор мнемосхем, SVG widgets, bindings, animation, reusable templates, runtime navigation | 0% | PLACEHOLDER в PR #263 |
| Alarms / events | Alarm classes, routing, lifecycle, ack, comments, shelving/suppression, history | 0% | PLACEHOLDER в PR #263 |
| Histories / trends | History extensions, sampling, retention, chart/table, range selection, export | 0% | PLACEHOLDER в PR #263 |
| Schedules / calendars | Weekly/calendar schedules, exceptions, special events, effective state, write integration | 0% | PLACEHOLDER в PR #263 |
| Users / roles / authentication | Login/session lifecycle, users, groups/roles, password policy, session expiry/revocation | 0% | NOT ACCEPTED; trusted principal boundary exists, but UI login/session E2E is absent |
| Authorization / audit | Object-level permissions, operator/admin separation, command authorization, immutable audit trail | 0% | NOT ACCEPTED in Workbench; full UI-to-RBAC acceptance absent |
| Licensing | Offline signed Host-ID licensing, point limits/packs, expiry/revocation and enforcement | 0% | NOT AUDITED in PR #263; must inspect Rust base before assigning product readiness |
| Deployment / provisioning | Build immutable station artifacts, validate, stage, activate, rollback, generation fencing | 0% | NOT ACCEPTED in Workbench; production provisioning path is separately gated in base matrix |
| Remote management | Secure remote station access, remote software management, version compatibility and signed updates | 0% | NOT ACCEPTED in Workbench; N5 capability is benchmark, AVIC E2E not shown |
| Diagnostics / service health | Service state, logs, metrics, faults, communication quality, actionable diagnostics | 0% | PARTIAL foundations elsewhere; no complete Workbench diagnostics acceptance |
| Backup / restore / migration | Consistent project/station backup, restore validation, versioned migration and rollback | 0% | NOT AUDITED in PR #263 |
| Localization / themes / accessibility | RU/EN coverage, light/dark theme, keyboard navigation, focus and usable scaling | 10% | PARTIAL; RU/EN toggle exists; full translation/theme/accessibility acceptance absent |
| Extension / module lifecycle | Versioned extension contracts, signature verification, compatibility, install/update/rollback | 0% | NOT AUDITED in PR #263 |

### Workbench UI acceptance gates

1. **Menu and shell gate:** verify every top-level menu, submenu, toolbar, pane, tab, context menu and keyboard shortcut against direct Niagara 5 evidence. Remove AVIC-specific invented navigation where it conflicts with verified N5 behavior. Keep only AVIC-specific additions that do not break the interaction model.
2. **Object interaction gate:** every tree node type must have an explicit action contract for single-click, double-click, right-click, overflow menu, drag source, drop target, properties and permissions. Unsupported actions must be disabled with a reason, not silently inert.
3. **Editor gate:** FBD, graphics, alarms, histories and schedules are separate functional editors backed by Rust-owned models and commands. A placeholder is 0%, not a partial editor.
4. **Security gate:** browser identity comes only from the trusted Rust Host session. Login, logout, expiry, revocation, RBAC, audit and command authorization must be exercised end-to-end. No browser-to-worker path.
5. **Runtime gate:** live device values must travel C Worker → authenticated Data Plane → Rust Station Runtime → Engineering API → HTML. Writes must use the Rust Command Engine and must be confirmed by independent device readback.
6. **Deployment gate:** PC and controller use the same station artifact and runtime contract. Engineering UI may be absent on the controller; Station Runtime must continue operating independently.
7. **Cross-platform gate:** acceptance evidence includes Linux and Windows for engineering host/runtime, and target controller hardware/OS for deployment-specific behavior.

### Current full-product conclusion

- PR #263 is a Workbench shell slice, not a complete Niagara-equivalent product.
- The current Workbench readiness remains **36.75%** under the existing weighted formula.
- Exact Niagara 5 visual/interaction parity remains **0% confirmed** until direct N5 captures and scenario-by-scenario comparison exist.
- The 0% entries above are scoped to evidence in PR #263; they must not be used to erase prior Rust implementation. Each requires code inventory in the Rust-only base and a real acceptance test before its score is revised.
- No merge, production readiness or full Niagara 5 parity is implied by this matrix update.
