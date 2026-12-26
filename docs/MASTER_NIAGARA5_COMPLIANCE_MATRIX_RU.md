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

---

## BACnet: Niagara ZIP cross-check — PR #285

**Аудируемый кодовый срез:** c4ecf76a960d36351a458ca6bd66fe1dc3757158 (ветка work/bacnet-single-line-2026-12-20, PR #285).  
**Эталон:** предоставленный niagara.zip, Niagara 4.7.110.26 BACnet modules.  
**Важно:** это функциональная сверка с фактическим ZIP, не утверждение о полном Niagara 5 parity. Данный appendix не пересчитывает проценты в исторической таблице выше; их пересмотр требует отдельного полного exact-HEAD evidence audit.

### Что подтверждено в текущем AVIC-коде

| Niagara behavior / module evidence | AVIC evidence at audited HEAD | Оценка |
|---|---|---|
| Device Manager: device discovery and learn/accept workflow | BACnet/IP Device Manager, Discovery Inbox, explicit device acceptance, Who-Has endpoint and UI | PARTIAL — проверить все Niagara Device Manager columns/actions and manual add/config flows |
| Point Manager: Discover / Learn / import | Point Discover, separate Learn, property facets, array expansion, batch Station import and existing-point table | PARTIAL — full PointLearn type/facet behavior not yet proven |
| Point Manager: 18-column view | AVIC exposes an 18-field projection and column chooser | PARTIAL — field count matches, exact Niagara column IDs/order/visibility and semantics are not yet proven. Several AVIC fields explicitly show “Not modeled” (type, enabled fallback, tuning policy, ASN data type, device facets, conversion, write value) |
| Priority Array / commandable values | Live Priority_Array probe; writable only on explicit present or PROPERTY/UNKNOWN_PROPERTY absent evidence; lease + Station admission + WriteProperty + remote readback | PARTIAL — supported object/type coverage and physical simulator round-trip still need acceptance |
| BACnet schedules / calendars | Schedule discovery/details/import and calendar import routes exist in Engineering API | PARTIAL — compare all Niagara schedule types, export/edit/change-type actions and runtime behavior |
| BACnet history / Trend Logs | History import and record-read routes exist | PARTIAL — compare Trend Log Multiple, COV/interval extensions, typed records, alarms and retention |
| BACnet client COV | C Worker has confirmed/unconfirmed COV notification receive handlers | GAP — no COV Subscribe/Unsubscribe request path or subscription lifecycle was found in the audited C Worker/API |
| BACnet File objects and transfer | Niagara declares BacnetFile, ReadFileConfig, WriteFileConfig, and Workbench BacnetFileExportManager | GAP — no BACnet ReadFile/WriteFile API route or C Worker operation was found |
| BACnet server / exported local objects | Niagara declares BacnetServerLayer, export folders/tables, point descriptors and COV sources | NOT VERIFIED — incoming notification handlers are not proof of a complete local BACnet Server/export model |
| BACnet network services / diagnostics | Niagara declares IP, Ethernet and MS/TP link layers, BDT/FDT, router tables, APDU/RPM/segmentation overrides and operational metrics | PARTIAL / NOT VERIFIED — verify each manager, persisted model, runtime action and diagnostics independently |

### Specific defects fixed during this cross-check

1. **Scoped RBAC lease gate:** removed obsolete checks against the legacy installation cache from grant/renew/revoke handlers. The authoritative bacnet_lease_session() check enforces exact Installation/Project/Station scope. Regression assertions cover allowed Station and denied cross-Station access.
2. **Duplicate command lease:** Point Manager previously held a visible Station lease, while Write and Relinquish independently granted a second lease for the same point. Both operations now renew and reuse the already-held lease; they do not create a competing lease or revoke the operator's lease after the command.

These changes are code changes, not proof of successful hardware round-trip. CI for this exact HEAD must pass before build/test claims are made.

### Next implementation order from Niagara ZIP

1. **COV client lifecycle:** add typed SubscribeCOV/SubscribeCOVProperty and Unsubscribe paths, process/device/object/property binding, confirmed/unconfirmed mode, lifetime/renewal, invoke correlation, ACK/Error/Reject/Abort/timeout, reconnect and worker-restart resubscription. Keep notification reception and subscription management as one coherent client feature.
2. **BACnet File transfer:** add typed ReadFile/WriteFile contracts, stream access and record access, bounded chunks, negotiated APDU/segmentation limits, timeout/cancel, remote file metadata, atomic Station FileStore staging/commit, audit and permissions. Do not expose partial uploads as committed files.
3. **Point Manager parity:** extract the exact 18 Niagara column definitions and their bindings from the Workbench descriptor/behavior; map each to canonical Station fields or explicitly mark unsupported. Do not use discovery cache as a substitute for persisted Station fields or Runtime samples.
4. **Server/export model:** implement Local Device, exported object descriptors, write-property dispatch, COV source and notification-class/event behavior through Rust Station authority with the C worker restricted to BACnet transport/APDU.
5. **Network and diagnostics parity:** BDT/FDT/Foreign Device registration, router table, APDU/RPM/segmentation overrides, poll ordering, metrics and MS/TP operational acceptance. The existing separate MS/TP fail-closed stub is not an operational link layer.

### Evidence boundary

The ZIP extraction report inventories module descriptors and classes. Class names establish declared Niagara types and module dependencies; they do not prove exact algorithms or runtime behavior by themselves. Exact parity for each row requires descriptor/property inspection, selective bytecode/behavior analysis where needed, and executable AVIC tests. Do not mark a feature complete merely because its Niagara class name appears in the archive or an AVIC placeholder/UI entry exists.

