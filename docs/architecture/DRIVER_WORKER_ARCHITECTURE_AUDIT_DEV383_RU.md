# AVIC — аудит соответствия BACnet и Modbus архитектуре C Workers, DEV383

Дата: 2026-12-02
Ветка: feature/c-native-workers-next-wave-dev353b
PR: #124 (Draft)
Базовый HEAD: 6d49b70c1a0f61648ada83f55d6a27775c0d25f5

## Нормативные ограничения

Аудит выполнен по принятому ADR docs/architecture/ADR_PROTOCOL_DRIVERS_C_WORKERS_ONLY_RU.md и контрактам IPC v1 / STOP v1:
- каждый протокол — отдельный C Worker; Python protocol adapter/fallback и Python process launcher не являются целевой реализацией;
- Rust Supervisor — единственный владелец launch/stop/restart/watchdog/timeout/process identity/fencing/recovery;
- STOP v1: correlation ID + lifecycle attempt ID + точный ACK, Generation/process identity checks; чужой, повторный или устаревший ACK — protocol violation; нарушение переводит процесс в quarantine;
- C Worker не владеет durable storage и не пишет disk WAL/spool;
- телеметрия идёт из C Worker напрямую в Rust Station Runtime по authenticated binary Data Plane IPC; Supervisor не является telemetry proxy;
- Station Runtime проверяет Worker ID, Session, Generation, Epoch, sequence и admission; transport/ingress ACK не равен DURABLE_COMMITTED;
- команды не обходят Station Runtime Command Engine и обязательные LEASE → ARB → VALID;
- Windows и Linux обязательны. Legacy пути маркируются NON-EXECUTING, а не оставляются fallback.

## Проверенное состояние на базовом HEAD

### Modbus TCP / RTU
Путь: AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/native-workers/c-worker/.

Подтверждено:
- На базовом HEAD DEV383: один C executable avic-modbus-c-worker обслуживал два Driver ID/режима modbus-tcp и modbus-rtu. Это исправляется в DEV386: два отдельных executable с compile-time транспортной границей.
- libmodbus используется для TCP и RTU; заявленный scope ограничен чтением FC01/02/03/04;
- CMake явно линкует Windows Rpcrt4 и ws2_32;
- Linux PTY/simulator и sanitizer результаты записаны в DEV372–DEV382 log для конкретных SHA, но не являются hardware acceptance.

Архитектурные разрывы:
1. Worker использует собственный 4-byte length-prefixed JSON протокол поверх stdin/stdout (jansson). Это само по себе не является нарушением: утверждённый Host Control IPC v1 использует framed JSON. Но нужно доказать точное соответствие общей схеме avic.driver.ipc v1, включая READY/configure/start/heartbeat/STOP v1, строгую корреляцию, scope и fencing. Этот stdio control channel нельзя путать с отдельным бинарным Worker Data Plane v1 (AVWK, 108-byte header), который должен идти напрямую в Station Runtime.
2. Флаги initialized/supervisor_handshake/configured/started и собственная request/response обработка не доказывают Supervisor ownership или STOP v1.
3. RTU serial ownership в документации DEV249/250/251 обеспечивался Python SerialPortLease; это не эквивалент Rust Supervisor-owned serial lease и не может оставаться production authority.
4. JSON/stdin/stdout не доказывает прямой bounded telemetry ingress в Station Runtime, durable receipt semantics или отсутствие промежуточного Python adapter.
5. Read-only FC01/02/03/04 должен оставаться read-only; любая запись запрещена до отдельного Command Engine пути.

Статус: IMPLEMENTED partial protocol C Worker; NOT ARCHITECTURALLY ACCEPTED.

### BACnet/IP
Путь: native-workers/bacnet-c-worker/.

Подтверждено:
- отдельный C target, BACnet/IP datalink; simulator ReadProperty ACK/Error acceptance записан для конкретного SHA;
- исходник также использует 4-byte length-prefixed JSON over stdin/stdout, собственные handshake/config/start flags и JSON request/response.

Разрывы:
1. JSON stdio control transport допустим только как точная реализация Host Control IPC v1; текущий код должен пройти контрактную проверку READY/configure/start/heartbeat/STOP v1, correlation, scope и fencing. Это не бинарный Data Plane v1.
2. Нет подтверждённого Rust Supervisor lifecycle ownership и прямого Station Runtime ingress.
3. ReadProperty ACK/Error — protocol-level result, не durable telemetry receipt и не physical readback.
4. Discovery event stream, COV, segmentation, BBMD/Foreign Device и hardware acceptance открыты.

Статус: IMPLEMENTED partial BACnet/IP C Worker; NOT ARCHITECTURALLY ACCEPTED.

### BACnet MS/TP
Путь: native-workers/bacnet-mstp-c-worker/.

Подтверждено:
- отдельный CMake target и pinned BACnet Stack commit 45f9831996f1a17504a790da91a4113f2974595c;
- MS/TP datalink включён отдельно (BACDL_MSTP=ON, BACDL_BIP=OFF);
- config validator ограничивает линию 8N1 и проверяет MAC/baud;
- Windows/Linux build + config CTest зафиксированы для конкретного SHA.

Критический разрыв:
- src/main.c не запускает стек и возвращает 78 для обычного запуска. Прямо указано отсутствие Supervisor IPC, serial lifecycle и Station Runtime Data Plane admission.
- Нет работающего MS/TP token/FSM service loop, RS-485 HAL lifecycle, Rust serial lease, telemetry ingress, ReadProperty correlation/retry/fencing, timing/fault tests или physical acceptance.
- Сборка upstream stack и config CTest не означают operational Worker.

Статус: SPECIFIED + CONFIG FOUNDATION; NOT AN OPERATIONAL WORKER.

## Обнаруженный конфликт в Supervisor registry

В rust/avic-system-runtime/src/worker_registry.rs enum WorkerRuntimeProfile и parser допускают PythonXknx / python_xknx. Это противоречит принятому C-only ADR (KNX также только C Worker). Не добавлять Python profile и не использовать его как fallback. До acceptance необходимо убрать его из исполняемой registry schema/launch path и обновить отрицательные tests/migration, сохранив безопасный отказ от старых registry entries. Это общий architecture blocker.

## Обязательная последовательность закрытия

### Gate A — Supervisor Control Plane
- Свести BACnet/IP, BACnet MS/TP и Modbus к единому утверждённому Host Control IPC v1. Framed JSON stdio допустим для control plane, если строго соответствует общей схеме; protocol-specific message dialects и отдельные lifecycle реализации не допускаются.
- Rust Supervisor запускает процессы только из защищённого Worker Registry, сверяет executable identity/hash с удерживаемого handle; PID сам по себе недостаточен.
- READY handshake и binding PREPARED → LAUNCHING → READY → ACTIVE → REVOKING → REVOKED с Worker/Session/Generation/Epoch.
- STOP v1 с correlation ID + lifecycle attempt ID, точным ACK, process identity/Generation checks, timeout, bounded reap и quarantine при неоднозначности. Никакого Python subprocess launcher.
- Windows: удерживаемые handles, отсутствие TOCTOU, Named Pipe peer PID/process creation/executable identity, ACL; Linux: peer credentials, protected UDS, containment.
- RTU и MS/TP serial lease выдаёт и удерживает Rust Supervisor; один владелец физической линии. Python lease не является authority.

### Gate B — Data Plane
- Отдельный от Host Control канал: общий C/Rust binary Data Plane v1 и реальные UDS/Named Pipe transports непосредственно между C Worker и Rust Station Runtime.
- Worker отправляет только bounded telemetry/events; никакого disk WAL/spool и прямого доступа к Core DB/Historian/Alarm/FBD.
- Rust Station Runtime выполняет admission с session/generation/epoch/sequence checks, bounded queues, backpressure и раздельными telemetry/event quotas.
- Развести TRANSPORT_ACK, VOLATILE_ACCEPTED и DURABLE_COMMITTED. Durable receipt — только после Rust Station Runtime journal barrier.
- Fault injection: потерянный/повторный/чужой ACK, stale generation/session, disconnect, queue full, process exit before ACK, WAL sync failure, crash/replay.

### Gate C — BACnet/IP
- Сохранить отдельный BIP target; не включать MS/TP datalink в BIP.
- Закончить discovery → typed device/point catalog pipeline с подтверждёнными manufacturer/model/source confidence.
- ReadProperty correlation, bounded timeout/retry, quality/freshness; затем COV/segmentation/BBMD только отдельными вертикальными срезами.
- Проверить ACK/Error/Abort/Reject, duplicate/late response, invoke-id reuse, restart/fencing, network loss и overload.

### Gate D — BACnet MS/TP
- Завершить upstream license inventory/SBOM/NOTICE для каждого распространяемого файла.
- Подключить реальный pinned MS/TP datalink и контролируемый RS-485 HAL; не допускать upstream port exit/abort из Worker.
- Реализовать bounded service loop с измеряемыми deadline/jitter; token passing, Poll For Master, Reply To Poll For Master, Test Request/Response, Data Expecting Reply/Not Expecting Reply, retry/timeout и recovery.
- Serial open/config/close/unplug/replug только после Rust serial lease; Windows COM и Linux tty — отдельные тестовые матрицы.
- PTY/virtual COM simulator tests, затем физический RS-485 acceptance. Token loop не блокируется IPC/WAL/fsync.

### Gate E — Modbus TCP/RTU
- Сохранить два Driver ID и два независимых executable: avic-modbus-tcp-c-worker и avic-modbus-rtu-c-worker. Общие исходники/библиотека допустимы; общий executable с переключением транспорта запрещён.
- Убрать production зависимость от Python launcher/SerialPortLease; lifecycle и serial lease принадлежат Rust Supervisor.
- Разделить protocol I/O task и IPC writer; никакого IPC/WAL/fsync в RTU timing loop.
- Negative/fault tests: illegal function/write attempt, invalid Unit ID, CRC/short frame, timeout/late response, wrong slave, reconnect, unplug/replug, serial contention, TCP reconnect, MBAP transaction mismatch, partial/oversized frames.
- Windows virtual COM и физические TCP/RS-485 устройства обязательны до hardware acceptance; Linux PTY не заменяет Windows acceptance.

## Статус отчётности

| Driver | SPECIFIED | IMPLEMENTED | TESTED | ACCEPTED |
|---|---|---|---|---|
| Modbus TCP | Да | Частичный C read-only Worker | Linux suite/sanitizers на записанных SHA | Нет |
| Modbus RTU | Да | Частичный C read-only Worker | Linux PTY/sanitizers на записанных SHA | Нет |
| BACnet/IP | Да | Частичный C Worker ReadProperty/codec | Simulator ACK/Error + Windows/Linux jobs на записанных SHA | Нет |
| BACnet MS/TP | Да | Config foundation + pinned stack target | Build/config CTest на записанном SHA | Нет |

Текущий HEAD DEV383 baseline: 6d49b70c1a0f61648ada83f55d6a27775c0d25f5. CI этого SHA на момент аудита queued; результаты не считаются passed до завершения exact-head jobs.

Решение: PR #124 остаётся Draft. Не ослаблять Architecture Gate, не переводить каталог в ACCEPTED, не добавлять Python fallback. Следующая реализация закрывает Gate A и B общим контрактом Rust Supervisor/Station Runtime, затем подключает протоколы к нему — без отдельных несовместимых транспортов.

 
## DEV386 — обязательное разделение Modbus TCP и RTU Worker

DEV386 изменяет целевую архитектуру по уточнённому постулату: Modbus TCP и Modbus RTU — разные процессы и разные C Worker executable, а не два режима одного бинарника.

- CMake собирает avic-modbus-tcp-c-worker и avic-modbus-rtu-c-worker из общего C source с взаимоисключающими compile definitions.
- main.c завершается ошибкой компиляции, если выбран ноль или два профиля; READY driver_id, configure и read scope проверяются относительно compile-time профиля.
- Driver Manager имеет независимые регистрации/пути для TCP и RTU; modbus-tcp не может выбрать RTU executable и наоборот. Старый c_worker_command оставлен только как compatibility alias для TCP.
- CoreApplication принимает c_modbus_tcp_worker_command и c_modbus_rtu_worker_command; прежний c_worker_command остаётся TCP-only alias.
- Каталог показывает доступность каждого драйвера отдельно. Наличие TCP executable не делает RTU доступным.
- Linux, ASan/UBSan и Windows UCRT64 workflow теперь собирают оба target; RTU protocol tests направляются на RTU executable, TCP tests — на TCP executable.
- Обновлены regression tests Driver Manager для отдельного RTU executable.

**Ограничения:** CI для DEV386 ещё не завершён на exact HEAD; физический RS-485/COM acceptance отсутствует. Разделение executable само по себе не закрывает Rust Supervisor-owned process lifecycle, Rust serial lease, общий Host Control IPC v1 или прямой Worker Data Plane v1. Modbus TCP/RTU остаются NOT ARCHITECTURALLY ACCEPTED.
