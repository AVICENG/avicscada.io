# DEV442 — BACnet/IP: gap-аудит интеграции с Rust Runtime

Дата: 2026-12-02  
Статус: AUDIT / IMPLEMENTATION NOT YET ACCEPTED  
Базовый commit: `5005c905b827ef13ba264e58df1246486cdc6be2` (PR #124 head)  
Назначение: зафиксировать обязательную миграцию BACnet/IP C Worker на нормативный Rust lifecycle и Station Data Plane без создания второго BACnet runtime.

## 1. Вывод аудита

BACnet/IP имеет полезную C-only основу, но пока не интегрирован в нормативный Rust runtime end-to-end.

Текущая цепочка реализации:
`Python Engineering/Core (configuration and compilation only) → Rust Host Control → Rust WorkerSupervisor → BACnet/IP C Worker → Steve Karg BACnet Stack`. Legacy Python adapter path was removed in DEV445; no Python protocol process or point publisher is active.

Целевая цепочка:
`Python Engineering/Core → Rust Host Control → Rust WorkerSupervisor → BACnet/IP C Worker`  
и отдельно:
`BACnet/IP C Worker → authenticated per-Worker Data Plane (UDS / Windows Named Pipe) → Rust Station Runtime ingress → Point Runtime / FBD / Alarm / Historian`.

Supervisor остаётся единственным владельцем process lifecycle. Он не становится telemetry proxy. C Worker не получает доступ к Core DB и не пишет в Historian/Alarm/FBD напрямую.

## 2. Что уже реализовано в BACnet/IP C Worker

Подтверждено по исходникам на базовом commit:

- Отдельный C executable `avic-bacnet-c-worker`, закреплённый upstream Steve Karg BACnet Stack.
- BACnet/IP transport build profile: BIP включён, MS/TP/BIP6/BACnet-SC отключены.
- JSON stdio IPC с 4-byte big-endian length prefix, лимитом 1 MiB, проверкой duplicate JSON keys.
- IPC scope: installation/project/station/driver_instance/worker/generation; входная sequence и UUID message/correlation.
- Lifecycle initialize/configure/start, Supervisor READY handshake, heartbeat, строгий STOP v1 ACK и get_status; legacy shutdown отклоняется.
- Read-only ReadProperty; write/write_point fail closed.
- Typed application value decoder и проверки malformed/truncated/trailing/context-specific/unsupported payload.
- Who-Is/I-Am discovery с bounded deadline, ограничением результата, проверкой Device Instance range и фиксацией duplicate Device Instance conflicts.
- ReadProperty ACK/Error/Abort/Reject/TSM timeout correlation.
- Отдельные remote UDP port и local bind port.

Эта база сохраняется. DEV442 не заменяет BACnet Stack и не создаёт новый protocol engine.

## 3. Архитектурные блокеры до Rust-level acceptance

### B1. Process ownership

Исторически существовали два Python пути: `BacnetCWorkerPointAdapter → NativeDriverWorker → subprocess.Popen → C Worker` и отдельный `BacnetIpClient`, который самостоятельно открывал UDP socket для Who-Is/ReadProperty. DEV445 удалил adapter, Python BACnet socket client/property reader/Trend integration и прямые UI endpoints для discovery/inspect/read-values/re-inspect. Это были два обхода правила «Rust Supervisor — единственный process owner» и запрета Python protocol I/O.

Требование:
- BACnet/IP должен быть зарегистрирован как trusted Worker profile/spec в Rust Host.
- Spawn, process identity, watchdog, restart, containment, generation fencing и reap выполняет только Rust `WorkerSupervisor`.
- DEV445: Python BACnet adapter, Worker launch/read/poll/publish path, direct UDP BACnet client, Python property reader/Trend integration, DriverManager factory and direct Python UI discovery/inspection/poll routes were deleted or fail-closed. Python cannot register a BACnet adapter factory.
- Нельзя включать два lifecycle owner одновременно; миграция выполняется с fail-closed переключением.

### B2. STOP v1 — C-side implemented, Host integration pending

C BACnet/IP Worker уже реализует Supervisor READY handshake, heartbeat, строгую проверку STOP v1 payload (`stop_version=1` + UUID `lifecycle_attempt_id`), correlated `stop_ack`, запрет legacy `shutdown` и ожидание EOF после ACK. В `tools/bacnet_c_worker_ipc_negative_acceptance.py` уже есть сценарий exact ACK / invalid STOP / EOF exit.

Оставшийся блокер не в отсутствии STOP v1 в C, а в полном интеграционном доказательстве:
- Rust production Host должен запускать именно этот BACnet executable через trusted Worker Registry и WorkerSupervisor;
- STOP ACK должен пройти через Rust dispatcher, после чего Rust проверяет process identity, EOF, отсутствие trailing frames и фактический process reap;
- timeout/неверный ACK/неподтверждённый reap → Quarantined; restart запрещён до fencing;
- добавить exact-head Rust Host + BACnet C Worker lifecycle acceptance на Linux и Windows.

### B3. Data Plane transport

Старый путь публикации BACnet значений в Python Point Runtime удалён в DEV445. Прямой Python UDP client также удалён, а UI endpoints discovery/inspect/read-values/re-inspect возвращают HTTP 503 без field I/O. C Worker lifecycle/read replies пока использует JSON stdio, но production telemetry route в Rust Station Runtime ещё не подключён; до DEV447–449 BACnet values не считаются опубликованными в AVIC Point Runtime.

В репозитории уже есть отдельные основы:
- общий C Worker Data Plane v1 frame codec;
- C Linux UDS client и Windows Named Pipe client;
- Rust frame validator, telemetry payload decoder, UDS/Named Pipe endpoints и per-Worker ingress lane.

Но эти основы не доказывают, что BACnet/IP подключён к ним через Supervisor-issued authenticated binding и Runtime admission. Само наличие SDK или endpoint не является интеграцией.

Требование:
- подключить C Worker к общему C SDK, не копируя и не форкая wire format;
- endpoint path, expected Host PID/UID/GID или Host SID, Worker ID и generation выдаёт доверенный Rust Host; они не принимаются из произвольного BACnet payload;
- телеметрия идёт напрямую в отдельный канал Station Runtime, не через Supervisor;
- Rust проверяет OS peer identity, Worker ID, generation, sequence, source binding, schema, point allow-list и admission approval;
- ACK Data Plane означает только admission/приём в bounded ingress, не подтверждение полевого BACnet ACK и не durable commit.

### B4. Point binding и качество

Удалённый Python adapter ранее содержал binding map, typed conversion, Status_Flags mapping, scale/offset и alarm forwarding; удалённые Python `BacnetObjectReader`/`TrendIQ3Integration` содержали Object_List/property inspection. Эти функции теперь являются обязательными требованиями к Rust Station Runtime ingress/value pipeline; перенос их реализации ещё не выполнен.

Требование:
- binding map становится частью доверенного Station Artifact/Worker profile и выдаётся при configure;
- Worker сообщает только external point key и typed value; source_id, generation и receive/server timestamps назначает доверенный Runtime;
- GOOD допускается только после успешного свежего poll и валидной BACnet response; timeout/TSM failure → COMM_LOST/STALE по Runtime policy;
- Status_Flags не должны автоматически превращаться в универсальный communication failure: fault/out_of_service/overridden/in_alarm сохраняются как отдельные quality/status/alarm признаки;
- Alarm/Historian/FBD получают данные только через Rust Station Runtime, без прямого вызова Python AlarmService из BACnet transport adapter.

### B5. BACnet operation scheduler

Сейчас C Worker обрабатывает ReadProperty/Who-Is синхронно в одном IPC command loop. Один долгий запрос блокирует последующие команды этого Worker.

Требование:
- bounded per-device/per-worker request scheduling;
- ограниченный in-flight count и total deadline;
- no catch-up burst; backoff/jitter только по утверждённой политике;
- cancellation и STOP race имеют детерминированную семантику;
- malformed/protocol error одного устройства не блокирует другие устройства;
- C Worker остаётся bounded и не создаёт disk spool/WAL/retry files.

## 4. Нормативные ограничения

- C Worker выполняет BACnet protocol I/O; Python не содержит BACnet transport/discovery/poll fallback.
- Rust Supervisor — единственный владелец процессов.
- Rust Station Runtime — владелец Point/Signal Runtime, FBD, Command Engine и durable WAL.
- Control Plane и Data Plane разделены.
- Worker Data Plane telemetry не является command channel. Физические команды будут идти только через отдельный Command Engine/Gateway с LEASE → ARB → VALID, fencing, generation, quality и interlock.
- BACnet/IP v1 остаётся read-only до отдельной безопасной реализации команд и readback semantics.
- C Worker не хранит durable telemetry/event spool; durable storage принадлежит Station Runtime.
- BACnet/IP и BACnet MS/TP остаются разными C Worker и разными datalink profiles.

## 5. План реализации DEV443+

1. **DEV443/444 — Rust Host Control lifecycle:** trusted BACnet/IP profile, immutable config contract, durable DriverInstance registration, Supervisor-owned spawn/READY/STOP v1/reap and quarantine; exact-process integration test added, exact-head CI pending.
2. **DEV445 — Python legacy removal:** удалены Python BACnet adapter, DriverManager factory/launch path и тесты удалённого адаптера; Python BACnet factory fail-closed.
3. **DEV446 — C Data Plane client:** линковка общего C SDK в BACnet/IP target; authenticated UDS/Named Pipe binding; Linux/Windows C golden-vector и transport tests.
4. **DEV447 — telemetry payload:** bounded polling batches, typed BACnet values, point allow-list, quality/freshness/source timestamp semantics; no Supervisor telemetry proxy.
5. **DEV448 — discovery events:** bounded `device_discovered` events через отдельный approved event path; evidence provenance и duplicate/conflict handling; overflow diagnostic, no silent drop.
6. **DEV449 — Runtime end-to-end:** реальные Rust Station Runtime ingress + BACnet simulator, generation/reconnect/crash/overflow tests.
7. **DEV450 — migration audit:** проверить отсутствие оставшихся Python BACnet runtime imports/factories/launch paths; не возвращать Python fallback.

## 6. Приёмочные ворота

Нельзя считать BACnet/IP Rust-integrated/production-ready, пока одновременно не выполнены:

- Linux и Windows exact-HEAD build для BACnet C Worker и общего C SDK;
- Rust tests для Host registration/start/stop/restart/quarantine и process reap;
- Linux UDS и Windows Named Pipe tests с реальной BACnet C Worker identity;
- cross-language C/Rust golden vectors;
- negative tests: wrong PID/SID/UID, wrong Worker ID, stale generation, replay/duplicate/gap, malformed/oversized payload, queue overflow, disconnect, timeout, STOP race;
- BACnet simulator ReadProperty ACK/Error/Abort/Reject/TSM timeout + discovery duplicate/conflict/range/overflow;
- Station Runtime подтверждает admission и публикует values с trusted source/generation/quality;
- Python protocol I/O, subprocess lifecycle и Point Runtime publication BACnet paths удалены/заблокированы;
- hardware acceptance и soak отдельно отмечены как pending до выполнения.

## 7. Статус DEV442

- SPECIFIED: целевая цепочка, ownership, lifecycle/data-plane границы и acceptance gates.
- IMPLEMENTED: существующая BACnet/IP C protocol foundation и отдельные общие Rust/C Data Plane foundations; DEV445 удалил legacy Python adapter, standalone Python BACnet socket/property stack, Python Trend inspector and blocked DriverManager/UI BACnet protocol paths.
- IMPLEMENTED: trusted BACnet/IP profile path and durable Register/Start/Stop DriverInstance dispatcher now exist in Rust Host Control; Start waits for RUNNING/READY and Stop requires STOP v1 + EOF + OS reap. Exact-process test exercises this path without Python.
- NOT IMPLEMENTED: BACnet C SDK Data Plane transport integration, trusted Station Runtime ingress, Rust binding/typed-value/quality/alarm/discovery publication pipeline, and end-to-end Runtime acceptance.
- TESTED: DEV444 exact-head Linux/Windows CI is pending; no test pass is claimed.
- ACCEPTED: нет.

Не повышать readiness процент по факту написания аудита. Следующие проценты меняются только после реализации и exact-HEAD проверок соответствующих ворот.
