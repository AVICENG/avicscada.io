# DEV346 — журнал разработки и проверок

Дата обновления: 30.11.2026  
Ветка: `runtime/station-runtime-foundation-dev346`  
PR: #83 (открыт, не слит)

## Назначение этапа

Первый инкремент Rust Station Runtime: generation-fenced Point/Signal foundation и явный локальный lifecycle. Это не готовый production Station Runtime и не реализация Site HA.

## Реализовано в коде

- отдельный Rust модуль `station_runtime`;
- состояния Prepared, Running, Stopped, Faulted;
- переход Running → Faulted блокирует дальнейшую публикацию значений;
- восстановление из Stopped/Faulted требует строго нового Generation;
- при подготовке нового поколения старые point values очищаются;
- single-writer mutation через `&mut self`;
- PointValue schema v1: value, quality, source/receive/server timestamps, source_id, generation, sequence, status_flags, schema_version;
- проверка schema version, source/point ID, Generation и монотонного sequence;
- source timestamp не синтезируется, если источник его не предоставил;
- snapshots возвращаются как согласованные копии.

## Архитектурная сверка

Обязательные решения:
- `ARCHITECTURE_CHANGE_GATE_RU.md`;
- `ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`;
- `AVIC_SITE_HA_ARCHITECTURE_RU.md`.

Сохранены границы:
- Supervisor управляет lifecycle процессов, не выполняет FBD и не является Point proxy;
- Station Runtime не подменяет Host Control;
- этот этап не реализует Command Engine / OWN и не отправляет физические команды;
- Worker Data/Command IPC остаётся отдельным контрактом;
- Embedded/JACE-class и Site HA — обязательные целевые требования, но ещё не реализованные функции.

## Тесты

Добавлены unit tests для:
- публикации только в Running;
- stale Generation и stale Sequence;
- перехода поколений только после остановки/отказа;
- очистки старого snapshot;
- отсутствия fabricated source timestamp;
- Faulted transition и блокировки публикации;
- запрета Faulted transition вне Running.

## CI — фактические результаты

После внесения архитектурных документов GitHub Actions запустил:
- Rust Supervisor CI, run #315 (ID `46462946943`), на commit `717ae6356fbc95428efec1587c9983dbea686c18`: Linux format/tests/Clippy — PASS; Windows format/tests — PASS; Windows Clippy на момент последней проверки — IN_PROGRESS.
- Core CI, run #1609 (ID `46462947027`): ожидает появления jobs; итог пока не подтверждён.

После этого в код добавлен Faulted lifecycle и два новых unit tests, затем обновлена документация. Эти более поздние commits ещё не проверены CI на точном HEAD. Результаты run #315 нельзя переносить на последующий HEAD.

## Не реализовано / ограничения

- полноценный FBD IR, deterministic scheduler и stateful block runtime;
- полный canonical driver quality mapping;
- bounded ingress/backpressure и transport observability;
- Worker ↔ Station Runtime Data/Command IPC;
- Command Engine / OWN, lease, arbitration, downstream fencing и ACK/Readback;
- persistence/checkpoint, replication, Witness и Site HA failover/failback;
- Embedded deployment packaging и аппаратная сертификация;
- Station Artifact validation, atomic activation и Hot Reload/state migration.

## Статус

**DEV346 — частичный фундамент; acceptance pending.** Не production-ready. Перед следующим расширением требуется получить CI на точном HEAD, включая Linux/Windows Rust checks и Core CI, затем продолжать bounded ingress/backpressure и versioned Worker Data Plane contracts.


## DEV346 — bounded telemetry ingress increment

Добавлено:
- rust/avic-system-runtime/src/station_ingress.rs;
- PointIngress с независимыми пределами max_items и max_bytes;
- reject-newest overflow без вытеснения уже принятых samples;
- FIFO dequeue и освобождение учтённой ёмкости только после успешного publish в StationRuntime;
- counters для accepted/dequeued/full/oversize/publish-rejected и текущей глубины;
- десять unit tests ingress: нулевые и чрезмерные лимиты, item capacity, single-payload byte limit, aggregate byte limit, пустой point ID, FIFO/reuse capacity, успешная доставка, сохранение rejected head, пустая доставка no-op.

Границы:
- очередь принимает только PointValue telemetry; physical commands/control events не представлены её API;
- generation/schema/sequence проверяет StationRuntime при publish_next; rejected head остаётся в очереди до явного discard/quarantine;
- byte accounting ограничивает envelope estimate, но не allocator/RSS;
- concurrency, Worker IPC, transport backpressure, per-source quotas и production sizing не реализованы.

Проверки на новом HEAD после этого изменения: НЕ ЗАПУСКАЛИСЬ / CI pending. Нельзя переносить предыдущие CI PASS на новый commit. До следующего этапа требуется Linux + Windows format/tests/Clippy и Core CI.


## Последняя фиксация после review ingress allocation

- PointIngress больше не резервирует всю максимальную ёмкость очереди при создании: VecDeque начинает с нулевой capacity и растёт только по фактическим принятым сообщениям, оставаясь ограниченным max_items/max_bytes.
- Текущий кодовый HEAD перед документированием delivery: fecfe0cf40edeaf6ed36c96e66a46f2711dbbce9.
- На последнем кодовом HEAD доступные GitHub workflow-run и commit-status endpoints ещё не проверены после delivery changes. CI не подтверждён и локальный Rust build не выполнялся.


## DEV346 — transactional ingress delivery

- Реализован PointIngress::publish_next(&mut StationRuntime): FIFO head передаётся через authoritative publish_point.
- Head удаляется и счётчик dequeued увеличивается только после успешной публикации.
- При отказе head сохраняется, rejected_publish увеличивается; доступны peek() и явный discard_front() для контролируемой обработки.
- Добавлены три теста: успешная публикация, stale-generation rejection без потери сообщения, пустая очередь.
- Всего ingress tests: 10. CI и локальная сборка на новом коде не подтверждены.


## DEV346 — Worker Data Plane v1.0 framing foundation

Добавлено:
- rust/avic-system-runtime/src/worker_contract.rs и регистрация модуля;
- C header rust/avic-system-runtime/include/avic_worker_data_v1.h;
- фиксированный 108-byte big-endian frame header и предел payload 1 MiB;
- message kinds HELLO/READY/TELEMETRY_BATCH/HEARTBEAT/ACK/NACK;
- fail-closed parser: magic/version/header/kind/flags/length/worker ID/generation/sequence/message shape/correlation;
- шесть unit tests на корректный frame и негативные случаи;
- русская спецификация WORKER_DATA_PLANE_V1_RU.md.

Границы: нет IPC endpoint, C encode/decode SDK, typed payload codec, OS identity binding, runtime-issued generation/session, replay/gap state, end-to-end backpressure или integration tests. Не считать C Worker подключённым или готовым к эксплуатации.


## Rust CI run #332 — formatting feedback and correction

- Run #332 (ID 46465478255) проверил merge ref, содержащий кодовый commit 3ea50ee071662e17ab49829e31ea56e783e9ebd5.
- Linux `cargo fmt --check` выявил только Rustfmt formatting differences в `lib.rs`, `station_ingress.rs`, `worker_contract.rs`; Rust tests и Clippy были пропущены из-за fail-fast. Windows job был отменён после обновления PR.
- Форматирование исправлено по точному diff Rustfmt; отдельные изменения внесены в последующих commits.
- Текущий HEAD 8860b3922667cad0fd3abd584105dd5728ad69e9. Новый Rust CI run #335 (ID 46465792095) запущен на текущем HEAD; Linux/Windows jobs ещё выполняются. Core CI run #1629 пока без опубликованных jobs.
- Никакой PASS не заявляется до завершения run #335 и проверки Core CI.


## DEV346 — обязательная изоляция каждого Worker/драйвера

По обязательному архитектурному решению добавлен модуль rust/avic-system-runtime/src/worker_ingress.rs:
- регистрация Worker до приёма данных; неизвестный Worker не может создать себе lane;
- закрепление source_id за Worker и отказ при попытке подмены источника;
- независимые per-Worker очереди, item/byte limits и counters;
- отдельный общий Station budget как дополнительный предел;
- round-robin scheduling: по одной записи за вызов на Worker lane;
- отклонённый sample остаётся в своей lane, но не блокирует обслуживание соседнего Worker;
- hard ceilings на число Workers и бюджеты.

Добавлено 7 unit tests: регистрация/дубликаты, source binding, независимость item budget, fairness BACnet/Modbus, изоляция rejected head, global ceiling, max_workers.

В WORKER_DATA_PLANE_V1_RU.md закреплён обязательный Driver Admission Gate для BACnet/IP, Modbus TCP, MQTT, OPC UA, S7, KNX/XKNX и любого будущего драйвера. Проверки включают registry/OS identity, отдельные каналы, resource budgets, fairness, fault isolation, sequence/generation, quality mapping, lifecycle, observability и CI acceptance. Отсутствие теста означает NOT PASSED.

Важная граница: код реализует локальные независимые очереди и справедливое обслуживание, но не отдельные OS IPC endpoints, OS authentication, C codec или end-to-end backpressure. Нельзя объявлять какой-либо драйвер допущенным к production до прохождения полного per-driver admission gate.

CI на текущем HEAD после этих изменений должен быть запущен и проверен отдельно; до получения точных результатов статус — PENDING.

## DEV346 — Linux authenticated per-Worker IPC endpoint (increment)

Добавлен `rust/avic-system-runtime/src/worker_uds.rs`, включённый только на Linux:
- отдельный UDS endpoint для одного Worker ID;
- kernel peer authentication через `SO_PEERCRED` с точным PID/UID/GID binding;
- проверка соответствия frame.worker_id endpoint identity;
- bounded header-first read: payload length проверяется до allocation, максимум 1 MiB;
- read timeout per endpoint и cleanup socket path при Drop;
- два Linux unit tests: ожидаемый процесс принимается, чужой Worker ID отклоняется.

Это транспортный slice, не завершённый Data Plane: нет постоянной multi-frame сессии, write path, rate limiting, Supervisor Registry integration/reconnect manager, nonce/replay cache и Windows Named Pipe. Каталог сокетов должен заранее создаваться Host с ограниченными правами. При перезапуске Worker ожидаемый PID должен быть обновлён доверенным Supervisor.

Текущая проверка CI должна выполняться на новом точном HEAD; локальный cargo test не запускался. Нельзя считать transport production-ready до Linux + Windows acceptance и полного Driver Admission Gate.

## DEV346 — программное принуждение Driver Admission Gate

Добавлен `rust/avic-system-runtime/src/driver_admission.rs`:
- десять обязательных evidence на конкретный Worker: Registry, OS authentication, resource isolation, fairness, fault isolation, sequence/generation, quality mapping, exclusive lifecycle, observability, CI acceptance;
- отказ с полным списком отсутствующих evidence;
- approval с закрытыми полями, привязанный к Worker ID и DriverProtocol;
- `WorkerIngressHub::register_worker()` теперь требует такой approval; свободная регистрация по Worker ID исключена.

Добавлены четыре unit tests admission gate: пустые evidence дают отказ с 10 пробелами; approval привязан к конкретному Worker/protocol; небезопасный Worker ID отклоняется; отсутствие CI PASS блокирует допуск.

Важно: тестовые fixtures создают синтетические evidence только для проверки API. Production-путь обязан собирать evidence из фактической OS transport/Registry/Runtime/CI интеграции; текущий Linux UDS slice ещё не подключён к WorkerIngressHub и не формирует автоматическое approval.

Текущий точный HEAD после всех инкрементов должен пройти новый Rust CI и Core CI; пока результатов для этого HEAD нет, тестовый статус не подтверждён.

## DEV346 — Worker protocol profile binding

`WorkerIngressHub` сохраняет одобренный `DriverProtocol` в конкретной lane и предоставляет read-only `worker_protocol(worker_id)`. Это не позволяет потерять различие между BACnet/Modbus/MQTT профилями после admission. Добавлен тест, проверяющий сохранение профиля BACnet.

Тестовый объём новых модулей: WorkerIngressHub — 8 unit tests; DriverAdmissionGate — 4 unit tests; Linux Worker UDS — 3 unit tests. Это перечень добавленных тестов, не результат их запуска: CI для точного текущего HEAD пока не опубликован.

## Linux UDS hardening tests

Дополнительно добавлены проверки отказа при несовпадении kernel peer PID и при попытке bind в небезопасном общем каталоге (например, `/tmp`). UDS endpoint теперь требует существующий Host-owned private parent directory с отсутствием group/other permissions и отвергает symlink path collisions. Итого Linux UDS test cases: 5 (все добавлены в код; выполнение не подтверждено CI).

## Admission evidence provenance — fail-closed

Review выявил риск: если production caller мог бы публично выставить все bool evidence в true, gate был бы формальным. Исправлено: поля DriverAdmissionEvidence приватны; полный synthetic evidence factory существует только под `cfg(test)`. Production API пока не предоставляет способ вручную получить approval. До реализации trusted evidence providers WorkerIngressHub production-регистрация закрыта. Это сознательное fail-closed состояние.

## UDS filesystem hardening

Worker UDS bind теперь требует абсолютный Unix socket path длиной не более 100 bytes, Host-owned private parent directory (UID Host, mode без group/other permissions) и выставляет socket file mode 0600. Ошибка настройки nonblocking cleanup удаляет созданный socket. Добавлены тесты kernel PID mismatch, небезопасного parent directory и режима socket 0600. Linux UDS test inventory: 6.

## DEV346 — per-Worker session generation / replay fencing

Добавлен `worker_session.rs` и guard встроен в Linux UDS ingress:
- generation задаётся Host при создании endpoint;
- проверяются Worker ID и точное generation;
- sequence строго монотонный, duplicate/out-of-order отклоняются;
- пропуск sequence возвращается как явный SequenceGap, не скрывается;
- переход generation только вверх с обнулением sequence; старое generation fenced out;
- Linux endpoint принимает только TELEMETRY_BATCH/HEARTBEAT.

Добавлены 4 unit tests worker_session и UDS replay integration test. Обновлённый test inventory: WorkerIngressHub 8; DriverAdmissionGate 4; WorkerSessionGuard 4; Linux UDS 7. Это тесты в исходном коде, не подтверждение успешного запуска.

## DEV346 — strict telemetry payload codec

Добавлен `worker_payload.rs`: schema v1, batch до 4096 points, explicit quality mapping GOOD/UNCERTAIN/BAD/COMM_LOST, per-point sequence, strict unknown-field rejection, source timestamp preservation, host-injected source_id/generation/receive/server timestamps и u32 status_flags validation. Добавлены 4 unit tests на декодирование/quality, отсутствующий source timestamp, unknown quality/field и bad schema/identity/timestamps.

Codec пока не подключён к Worker UDS → WorkerIngressHub → StationRuntime delivery. Не заявлять end-to-end telemetry ingestion.

## DEV346 — trusted UDS source binding and typed batch decode

Linux WorkerUdsEndpoint теперь получает source_id из Host при bind и реализует `receive_telemetry_batch`: после OS peer authentication, Worker ID, generation и sequence проверки выполняет strict payload decode; source_id/generation/receive/server timestamps инжектируются Host-слоем. Добавлен Linux UDS integration test на реальный socket и payload decoder. Worker UDS test inventory: 8; Worker payload codec: 4; Worker session guard: 4.

Это пока one-frame receive/decode slice, не постоянный runtime ingestion loop. Supervisor Registry → PID/generation lifecycle, WorkerIngressHub enqueue/publish automation, Windows transport, reconnect/backpressure и durable replay state остаются открытыми.

## DEV346 — атомарное принятие batch по Worker

Добавлен `WorkerIngressHub::enqueue_batch`. Проверки всей партии выполняются до мутации очереди: Worker identity/source binding, point IDs, per-Worker item/byte budget и общий Station budget. При любой ошибке партия отклоняется целиком, без частичной записи и изменения счётчиков принятых значений.

Добавлены 3 unit tests: превышение лимита lane, превышение глобального лимита, подмена source_id внутри batch. Это локальная атомарность admission; подтверждение доставки, ACK/NACK и retry ещё не реализованы.


Дополнительное усиление atomic batch admission:
- предварительно проверяется количество элементов до выделения временного буфера;
- размер временного буфера ограничен per-Worker лимитом;
- значения сериализуются один раз, подготовленные записи помещаются в lane только после полной проверки партии;
- пустые партии отклоняются;
- добавлены тесты station-wide item ceiling и empty batch.

Эти тесты добавлены в исходный код; их выполнение ожидает CI на точном HEAD.


## DEV346 — transactional Worker frame delivery

WorkerIngressHub получил `enqueue_batch()` с атомарной проверкой полного batch до изменения очереди: Worker identity/source binding, point IDs, per-Worker item/byte limits и Station-wide budgets. Частичное принятие одного frame запрещено.

WorkerSessionGuard разделён на preview/commit. Linux UDS `receive_and_enqueue()` фиксирует frame sequence только после успешного полного enqueue. При переполнении/ошибке batch не попадает в очередь и sequence не advances, что сохраняет возможность повторить тот же frame после восстановления backpressure. После успешного enqueue повторный frame отклоняется.

Проводной ACK/NACK, durable delivery journal, sender retry/backoff и полная end-to-end backpressure сигнализация ещё не реализованы. Поэтому delivery receipt на стороне Worker пока отсутствует.

## Актуальный inventory DEV346 unit tests (после transactional ingress)

- WorkerIngressHub: 10 (включая atomic batch quota/source spoof rejection).
- DriverAdmissionGate: 4.
- WorkerSessionGuard: 4.
- Worker payload codec: 4.
- Linux UDS: 8 (включая typed payload decode, replay rejection, PID mismatch, private directory/socket mode и bounded accept).

Это число test cases в исходниках на текущем increment; оно не является фактом успешного выполнения. Требуется CI на точном HEAD.

## DEV346 — transactional UDS → Worker lanes → Point Runtime integration

Публичный production entrypoint UDS теперь только `receive_and_enqueue()`: raw receive и decode-only методы оставлены внутренними/test-only. Он сериализует приём на endpoint, выполняет peer/frame/session checks, strict decode, атомарный enqueue полного batch в индивидуальную Worker lane и только после успеха фиксирует frame sequence. Это не позволяет переполнению очереди привести к частичному batch или потере возможности retry того же sequence.

Linux UDS integration test расширен до фактической цепочки: authenticated socket → typed telemetry decode → WorkerIngressHub → fair publish → StationRuntime Point snapshot. Отдельный retry test подтверждает, что batch, отклонённый из-за маленькой lane quota, не фиксирует sequence; тот же frame принимается после восстановления ёмкости.

Актуальный test inventory в исходниках: WorkerIngressHub 12; DriverAdmissionGate 4; WorkerSessionGuard 4; Worker payload codec 4; Linux UDS 9. CI run на точном HEAD пока не подтверждён.

## Коррекция payload timestamp contract

Strict telemetry codec дополнительно требует `server_timestamp_ns >= receive_timestamp_ns`; пустой items[] теперь отклоняется как InvalidItems отдельно от превышения max batch size. Добавлен тест на обратный порядок Host timestamps.

Дополнительная защита телеметрии: decoder отклоняет повторяющийся `point_id` в одном batch до admission в очередь. Это предотвращает poison head, который иначе мог бы блокировать конкретную FIFO lane при конфликте sequence. Добавлен unit test; фактическое выполнение ожидает CI на актуальном HEAD.


## DEV346 — Linux UDS delivery ACK/NACK

Добавлен первый wire-level receipt для telemetry batch:
- успешный atomic enqueue в Worker lane + commit frame sequence → `ACK`;
- strict payload rejection → typed `NACK` code 2;
- lane backpressure → typed `NACK` code 1;
- прочий admission rejection → typed `NACK` code 3;
- ответы отправляются на том же authenticated one-frame UDS connection с echo correlation ID;
- `TELEMETRY_BATCH` теперь обязан содержать ненулевой correlation ID;
- bounded write timeout применяется к ответу.

В Linux UDS integration tests добавлены проверки ACK после полного batch admission и NACK при заполненной lane; проверяется correlation ID, а также сохранение возможности повторить frame после NACK/backpressure.

Важно: ACK подтверждает только admission в Host ingress lane. Он не подтверждает публикацию точки в StationRuntime, выполнение физической команды или readback. Durable receipt cache/idempotent replay, sender retry/backoff, Windows Named Pipe и C SDK ещё отсутствуют. При потере ACK после enqueue повторный frame пока будет отклонён replay guard; exactly-once не заявляется.

Тесты добавлены, но их выполнение на текущем HEAD не подтверждено. Требуется Rust CI на актуальном commit, затем OS acceptance.


## DEV346 — CI result for ACK/NACK + Worker ingress (30.11.2026)

Проверенный commit: `a0bc0aded4071afb62e118f9395bf3e296f8225b`.

**AVIC Rust Supervisor CI #416** (run ID `46474442197`):
- Linux: format PASS, 142 unit tests PASS, Clippy `-D warnings` PASS.
- Windows: format PASS, 142 unit tests PASS, Clippy `-D warnings` PASS.
- Включает ACK после успешного atomic batch admission и NACK при lane backpressure; тест retry использует фактическую длину ответа из frame header.
- Исправлена Clippy-замечание в подсчёте байтов очереди через `saturating_add`.

**AVIC Core CI #1710** (run ID `46474442218`) на том же commit на момент записи ожидает запуска jobs; результат Core CI пока не подтверждён.

Это подтверждает Rust unit/build/format/Clippy на Linux и Windows. Это не заменяет OS acceptance реальных C Workers, Windows Named Pipe Worker Data Plane, Supervisor Registry/PID lifecycle integration, durable ACK receipt/idempotency или аппаратные BACnet/Modbus acceptance.


## DEV346 — Supervisor-bound UDS endpoint lifecycle

Добавлен `WorkerRuntimeBinding` (PID из OS child handle + generation + lifecycle state) и `WorkerUdsEndpointManager`:
- endpoint не создаётся до READY и наличия живого PID;
- PID/generation change вызывает close + rebind;
- остановка или выход из READY удаляет endpoint;
- combined `watchdog_tick_with_worker_data_plane` сверяет endpoint registry после watchdog цикла;
- отдельные stop/restart/stop-all wrappers синхронно снимают endpoint;
- ошибка чтения binding из Supervisor снимает endpoint fail-closed, исключая сохранение старого PID.

Добавлены тесты READY gating, unchanged binding, generation rebind, unbind и fail-closed при недоступном Supervisor binding. Это тесты lifecycle/endpoint manager на Linux с текущим процессом как peer; они не являются тестом отдельного реального C Worker. Admission остаётся fail-closed: менеджер принимает только `DriverAdmissionApproval`; production evidence provider ещё не подключён.


## DEV346 — Supervisor-bound UDS lifecycle CI result

Проверенный commit: `88767f76f665051c383417a80df218d8dc3a5c7d`.

**AVIC Rust Supervisor CI #421** (run ID `46475848724`) — SUCCESS:
- Linux: format PASS, 144 unit tests PASS, Clippy `-D warnings` PASS.
- Windows: format PASS, 144 unit tests PASS, Clippy `-D warnings` PASS.
- Новые тесты покрывают READY-only endpoint bind, unchanged PID/generation, generation rebind, endpoint removal on not-ready, и fail-closed removal при невозможности получить Worker binding из Supervisor.
- Windows CI подтверждает совместимость общей Supervisor части; Linux UDS endpoint manager компилируется/тестируется на Linux, поскольку модуль платформенно ограничен.

**AVIC Core CI #1715** (run ID `46475848622`) на том же commit ожидал запуска jobs; результат Core CI не подтверждён.

Ограничения остаются: production Driver Admission Evidence Provider не подключён, реальный C Worker ещё не использует этот UDS SDK, Windows Named Pipe Worker Data Plane не реализован, и необходимы отдельные OS/service-account fault acceptance на реальных процессах.


## DEV346 — ACK-loss retry idempotency

Исправлен сценарий: пакет успешно попал в Worker ingress lane, но ACK потерялся в IPC. Ранее повторный кадр отвергался как replay, хотя Worker не мог узнать, была ли доставка принята. Теперь последний принятый TELEMETRY_BATCH распознаётся по generation + sequence + correlation_id; endpoint повторно отправляет ACK и не ставит тот же пакет в очередь второй раз. Повтор с тем же sequence, но другим correlation_id остаётся запрещённым. Добавлен тест session guard на повтор, повторное commit и попытку подменить correlation_id.

Ограничение: receipt хранится только в памяти текущей Worker session и только для последнего telemetry frame. Это не durable exactly-once и не переживает рестарт Host.


## DEV346 — ACK-loss retry idempotency / CI follow-up

Добавлена ограниченная in-memory идемпотентность последнего принятого TELEMETRY_BATCH:
- повтор с теми же Worker ID, generation, sequence и correlation_id получает ACK;
- payload не ставится в ingress queue повторно;
- повтор того же sequence с другим correlation_id отклоняется;
- session guard не изменяет состояние при duplicate receipt.

Тесты покрывают обычный retry, повторный commit без повторного продвижения sequence и попытку повторного использования sequence с другим correlation_id.

CI Rust run #424 (ID `46477196930`) был запущен на предшествующем commit `e01c5701bb3ca759a61147c949cbb9554533f34e`. Linux job обнаружил только rustfmt differences в `worker_session.rs`; форматирование исправлено в commit `9b9fb92a3f3a7d99ddc8f0e8351eb8c860896034`. Run #424 относится к старому SHA и не является проверкой текущего HEAD. Для текущего HEAD подтверждённого результата CI пока нет.

Ограничение протокола: correlation_id должен оставаться неизменным при повторной отправке того же содержимого и не использоваться повторно для другого payload. Receipt хранится только для последнего telemetry sequence в памяти текущей сессии. Durable exactly-once после рестарта Host не реализован.


## DEV346 — ACK retry payload fingerprint (30.11.2026)

Усилена защита последнего telemetry receipt:
- WorkerSessionGuard вычисляет SHA-256 точных байтов payload через существующую зависимость `sha2`;
- повторный ACK выдаётся только при совпадении Worker ID, generation, sequence, correlation_id и SHA-256 payload;
- повтор с теми же sequence/correlation_id, но изменёнными байтами payload отклоняется с `CorrelationIdPayloadMismatch`;
- header-only preview больше не может подтвердить повтор telemetry; UDS передаёт в session guard фактический payload после ограниченного чтения кадра;
- commit receipt сохраняет fingerprint только после успешного enqueue; fingerprint сбрасывается при смене generation.

Добавлен регрессионный тест: исходный пакет получает duplicate ACK eligibility, тот же пакет остаётся идемпотентным, изменённый payload с тем же correlation_id отклоняется. Проверка Rust CI на итоговом HEAD ещё не выполнена; результат не заявляется. Ограничение прежнее: fingerprint и receipt находятся в памяти и не переживают перезапуск Host.


## CI #428 — rustfmt correction

На точном HEAD `ed519c406c7232da11d644c12b8ae1c3f9719fd4` Rust CI #428 обнаружил только два форматирующих расхождения (перенос присваивания в `worker_session.rs` и сигнатуры `commit_sequence` в `worker_uds.rs`). Linux и Windows остановились на шаге format; unit tests и Clippy не запускались. Форматирование исправлено отдельным атомарным commit. Новый Rust CI должен пройти format, tests и Clippy на обновлённом HEAD; до его завершения результат не заявляется.


## Повторная CI-проверка после rustfmt correction

Форматирующие изменения включены в commit `9668906a4cce878eb430a36f1f0eac05e88e4ed6`. Поскольку перенос Git ref через Git Data API не инициировал Actions event, добавлена эта запись в build log обычным Contents API commit для запуска стандартных PR workflows. Новый SHA будет указан после появления workflow runs; пока успешный Rust/Core CI не подтверждён.


## DEV346 — C Worker Data Plane SDK foundation (30.11.2026)

Добавлен независимый C11 codec SDK:
- encode/decode 108-byte v1.0 header с big-endian integer fields;
- строгая валидация wire contract и fail-closed статусы;
- bounded payload до 1 MiB и borrowed payload view;
- общий golden vector `tests/golden_vector.hex`, используемый C и Rust tests;
- C tests на byte-for-byte encode, decode, invalid fields/frames, максимальный payload и пустой HEARTBEAT;
- CI matrix Linux + Windows и Linux ASan/UBSan job.

На момент записи исходники и workflow внесены, но новый C SDK ещё не прошёл CI. Это codec foundation, не рабочий IPC transport и не интеграция production C Worker. Текущий Modbus C Worker продолжает использовать legacy stdio Host Control handshake.


## C SDK CI # — correction of negative test vector

Первый C SDK CI (#46482991655) успешно сконфигурировал и собрал SDK на Linux, но один negative test завершился ошибкой из-за неверно изменённого байта в самом тесте: NUL terminator заменялся символом, что образовывало новую валидную строку Worker ID. Тест исправлен так, чтобы сохранить NUL и испортить padding byte; добавлена отдельная проверка недопустимого символа внутри Worker ID. ASan/UBSan выявили ту же ошибку теста, не sanitizer defect. Windows прогон был в работе на момент исправления. Результат повторной проверки ожидается.


Повторный C SDK CI запущен после исправления negative test vector. Новый run будет привязан к следующему PR HEAD; до его завершения C SDK остаётся NOT ACCEPTED.


## DEV346 — C Worker Data Plane SDK acceptance results

Точный проверенный code commit: `c25ef270467a801589e15880efbfaed3acda52d4`.

**C SDK workflow #46483188792 — SUCCESS**
- Ubuntu: configure, build, C codec tests — PASS.
- Windows: configure, build, C codec tests — PASS.
- Ubuntu ASan/UBSan — PASS.

**Rust Supervisor workflow #46483188702 — SUCCESS**
- Linux: 146 passed; Clippy `-D warnings` PASS; rustfmt PASS.
- Windows: 130 passed; Clippy `-D warnings` PASS; rustfmt PASS.

Первый прогон C SDK выявил ошибку тестового negative vector, а не codec. Тест был исправлен: отдельно проверяется ненулевой байт после NUL и запрещённый символ в Worker ID. Повторный Linux, Windows и sanitizer CI прошёл.

**Core CI:** полный Core CI для итогового PR HEAD ещё ожидает выполнения; предыдущий большой matrix run на предшествующем commit остаётся в работе на Windows Python matrix. Не заявлять общий Core CI PASS до завершения точного HEAD.

**Граница готовности:** C SDK — реализованный и проверенный codec foundation. Он пока не подключён к production C Workers и не является transport. Modbus C Worker продолжает legacy stdio Host Control handshake; миграция не начиналась.


## DEV346 — Linux C Worker UDS client (implementation in progress)

Добавлен `avic_worker_uds_client`:
- отдельное подключение к per-Worker Unix Domain Socket;
- проверка socket file type/owner/private mode;
- проверка peer PID/UID/GID через Linux SO_PEERCRED;
- bounded connect/I/O deadlines и partial read/write;
- только TELEMETRY_BATCH request, ACK/NACK correlation binding и bounded NACK payload;
- caller-retained exact frame bytes для безопасного повтора после timeout.

Добавлены fork-based mock-server tests для ACK, NACK, несовпадающего correlation_id, неверной peer identity и I/O timeout. В момент записи acceptance ещё не завершён. Windows Named Pipe, реальная связка с Rust endpoint и production Worker migration не реализованы.


## DEV346 — Linux UDS client CI acceptance

Проверенный code commit: `3c5d29ad7080e9e3a107de7268591ef9f6c701ca`.

**Worker Data Plane SDK CI #46484409751 — SUCCESS**
- Linux: codec + UDS client CTest 2/2 PASS;
- Linux ASan/UBSan: PASS;
- Windows: codec build + CTest PASS (UDS client Linux-only).

UDS test scenarios: ACK, NACK/error code, response correlation mismatch, peer PID mismatch, bounded I/O timeout. Исправлена очистка socket path после сценария peer identity rejection.

**Rust Supervisor CI #46484409739 — SUCCESS**
- Linux: 146 passed, Clippy `-D warnings` PASS, rustfmt PASS;
- Windows: 130 passed, Clippy `-D warnings` PASS, rustfmt PASS.

**Не пройдено/не реализовано:** end-to-end Rust UDS endpoint integration; Windows Named Pipe Data Plane; автоматический reconnect/backoff; durable ACK receipt; C Worker migration; real device acceptance. C Worker продолжает legacy stdio Host Control. Core CI полного PR HEAD остаётся pending из-за предыдущего долгого Core matrix run; общий Core CI PASS не заявляется.


## DEV346 — C client ↔ Rust Host UDS end-to-end test (pending)

Добавлен Linux-only Rust acceptance test `c_uds_client_interoperates_with_rust_worker_endpoint_end_to_end`:
- во время теста компилируется реальный C SDK codec + UDS client + небольшой C Worker helper системным C compiler;
- Rust запускает C helper как дочерний процесс и получает его PID;
- Rust WorkerUdsEndpoint привязывает endpoint к фактическим PID/UID/GID C Worker;
- C Worker отправляет telemetry frame, получает ACK от настоящего Rust endpoint;
- Rust проверяет correlation, admission в отдельную lane, затем публикацию PointValue в StationRuntime и trusted source/generation/timestamps/quality.

Тест добавлен в код, CI на текущем HEAD ещё не завершён. Он Linux-only; Windows Named Pipe, реальная миграция Modbus/BACnet production Workers и field acceptance не включены.


## DEV346 — C↔Rust UDS end-to-end acceptance — PASS

Проверенный code commit: `ac6529a44d4914c54bfed2177dbe2e307ef98b21`.

**Rust Supervisor CI #46485409128 — SUCCESS**
- Linux: 147 passed; среди них `c_uds_client_interoperates_with_rust_worker_endpoint_end_to_end` — PASS; Clippy `-D warnings` и rustfmt PASS.
- Windows: 130 passed; Clippy `-D warnings` и rustfmt PASS.

End-to-end тест компилирует C SDK helper системным C compiler, запускает его как дочерний процесс, привязывает Rust endpoint к kernel peer PID/UID/GID, отправляет telemetry, получает ACK, проверяет admission в Worker lane и публикацию в StationRuntime.

**Worker Data Plane SDK CI #46485409097 — SUCCESS**
- Linux codec + UDS mock acceptance: 2/2 CTest PASS;
- Linux ASan/UBSan PASS;
- Windows codec build/test PASS.

**Ограничения:** Linux UDS only. Windows Named Pipe transport не реализован; no durable receipt/retry journal; нет production C Worker migration и field device acceptance. Core CI полного PR HEAD пока pending в очереди предыдущего долгого Core matrix run. PR не сливать только на основании этих узких acceptance.


## DEV346 — Windows Named Pipe Data Plane implementation

### Added
- C Windows Named Pipe client with local-only AVIC pipe namespace, Host PID + TokenUser SID verification, overlapped bounded I/O, partial transfer handling, and strict ACK/NACK correlation.
- Rust `WorkerNamedPipeEndpoint`: per-Worker first-instance pipe, DACL restricted to Host/Worker SIDs, remote-client rejection, client PID + impersonated TokenUser SID validation, bounded frame handling, telemetry-only admission.
- `WorkerNamedPipeEndpointManager`: READY-only binding, PID/generation rebind, unbind on stop/degraded states, fail-closed reconciliation if Supervisor binding is unavailable.
- Windows Supervisor orchestration methods for watchdog reconciliation and synchronous endpoint removal before stop/restart/stop-all.
- Windows C mock-peer tests for actual C client ACK and NACK delivery.
- Windows Rust manager tests for lifecycle binding and pipe-name validation.

### CI acceptance
- Rust Supervisor CI `46490495920`: Linux PASS, Windows PASS; Windows 132 tests, Linux 147 tests; rustfmt and Clippy PASS on both.
- Worker Data Plane SDK CI `46490930237`: Linux CTest PASS, Windows CTest PASS (including Named Pipe C client ACK/NACK), Linux ASan/UBSan PASS.

### Remaining limitations
- Windows C↔Rust end-to-end transport test not yet implemented; do not treat mock-peer C tests + Rust manager tests as end-to-end acceptance.
- Windows service account/SID provisioning and deployed process-token access acceptance pending.
- No durable receipt across Host restart; no reconnect/backoff policy; no field-device acceptance.
- Production BACnet/Modbus C Workers still use legacy stdio Host Control; no production migration and no dual-owner operation.
- Core CI for the latest full PR HEAD is still pending; no full Core acceptance claim.


### Windows C ↔ Rust E2E acceptance — PASS

**Rust Supervisor CI #46491906001 — SUCCESS**
- Linux: 147 tests PASS, rustfmt PASS, Clippy PASS.
- Windows: 133 tests PASS, including `c_named_pipe_client_interoperates_with_rust_endpoint_end_to_end`, rustfmt PASS, Clippy PASS.
- Windows CI builds the C helper through CMake before running Cargo tests.

**Worker Data Plane SDK CI #46491905883 — SUCCESS**
- Windows C SDK build and CTest PASS, including mock Named Pipe ACK/NACK tests.
- Linux C SDK build and CTest PASS.
- Linux ASan/UBSan PASS.

The E2E test confirms real C SDK ↔ Rust Named Pipe interoperability in a separate-process Windows test, including PID/SID identity binding, telemetry lane admission, correlated ACK, and StationRuntime point publication.

**Still pending:** deployed Windows service identity/process ACL acceptance, durable receipt across Host restart, reconnect/backoff, real field-device acceptance, and production BACnet/Modbus Worker migration.


## DEV346 — bounded telemetry retry policy

### Added
- Common C API `avic_worker_send_telemetry_with_retry` plus platform convenience wrapper `avic_worker_uds_send_telemetry_with_retry`.
- Exact immutable frame bytes are reused across attempts; no sequence/correlation/payload mutation.
- Bounded attempts, total deadline, exponential backoff, capped delay and deterministic frame-derived jitter.
- Retries only connection/timeouts/I/O transient errors and NACK code 1 (ingress backpressure). Identity, protocol, correlation and other NACK errors are non-retryable.
- Per-attempt connect and I/O timeout budgets are constrained by the remaining overall deadline.
- Shared retry C module is linked by Linux UDS and Windows Named Pipe clients.

### CI acceptance
- Rust Supervisor CI #46493825192: Linux + Windows PASS; rustfmt and Clippy PASS both.
- Worker Data Plane SDK CI #46493825896: Linux 3/3 CTest PASS; Windows 3/3 CTest PASS; Linux ASan/UBSan PASS.
- Retry tests verify transient retry, NACK backpressure retry, non-retryable NACK, peer identity non-retry, max-attempt limit and exact-frame preservation.

### Reliability boundary
The retry wrapper depends on the Host's in-memory last-frame SHA-256 receipt to make a lost-ACK retry idempotent while the Host process remains alive. Durable receipt/ingress replay across Host restart remains a separate design stage; do not claim durable exactly-once delivery.


## DEV347 — bounded Worker ingress quarantine for permanent Point Runtime rejection (01.12.2026)

### Архитектурная сверка до изменения
- Проверены `ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md` (Station Runtime, Point/Signal semantics, Worker Data Plane, generation/sequence fencing) и `ARCHITECTURE_CHANGE_GATE_RU.md`.
- Изменяется только Rust Station Runtime Worker telemetry ingress. Host Control, Supervisor process ownership, Worker transport framing, Station Protocol и Command/OWN path не меняются.
- Телеметрия остаётся единственным типом данных в WorkerIngressHub. Физические команды не добавляются в telemetry queue.

### Реализовано
- Постоянные ошибки Point Runtime (`InvalidPointId`, `InvalidSourceId`, `UnsupportedSchemaVersion`, `StaleGeneration`, `StaleSequence`) переводят head lane item в отдельную bounded in-memory quarantine.
- `RuntimeNotRunning` классифицируется как временное состояние: исходное сообщение остаётся в очереди для повторной попытки после запуска Runtime.
- Quarantine ограничена 1 024 элементами и 64 MiB; исходное сообщение, Worker ID и причина сохраняются.
- Если quarantine заполнена, запись остаётся в исходной Worker lane; результат явно `QuarantineFull`. Потеря или автоматическое удаление не допускаются.
- Добавлен API `take_quarantined()` для явного получения старейшей записи и освобождения bounded capacity.
- Метрики показывают размер quarantine и per-Worker количество quarantined / quarantine-blocked.
- Fair round-robin между Worker lanes сохраняется; permanent poison item больше не блокирует последующие значения своей lane, пока есть quarantine capacity.

### Семантические ограничения
- Quarantine пока находится только в памяти и не является durable audit/dead-letter journal; при падении Host записи могут быть потеряны. До durable journal и recovery acceptance этот механизм — bounded runtime isolation, не гарантия сохранности.
- Никакая автоматическая смена Point Quality не выполняется из-за sequence gap или quarantine. Потеря/разрыв последовательности должна иметь отдельную нормативную политику по классу точки/драйвера; GOOD не синтезируется и quality не угадывается.
- `RuntimeNotRunning` остаётся retryable; generation/schema/sequence contract violations не повторяются бесконечно в head lane.
- Это не Command Engine, не OWN и не путь физических команд.

### Добавленные тесты
- Permanent stale-generation rejection moves the original sample to quarantine and makes it retrievable.
- Another Worker continues to publish after quarantine of a poison sample.
- RuntimeNotRunning retains the lane head and does not quarantine it.
- Full quarantine returns explicit QuarantineFull and preserves the rejected sample in its original lane.

### Статус проверки
- Source and tests committed to `runtime/worker-ingress-quarantine-dev347`.
- CI for the new DEV347 head has not yet completed; no test pass is claimed for this increment until Linux + Windows Rust CI and full Core CI complete on the exact head.
- Real driver acceptance and durable quarantine/recovery remain outside this increment.

### Архитектурная сверка после изменения
- Confirmed: one Station Runtime Point/Signal owner; Supervisor remains process/endpoint lifecycle owner; C Workers remain data producers; bounded per-Worker lanes and station budgets remain; no telemetry through Supervisor; no command bypass or dual owner introduced.
- Release/merge remains blocked on exact-head CI, dependency PR #82/DEV345 integration, and final architecture review.


## DEV347 — exhaustive rejection classification follow-up (01.12.2026)

- Code review выявил, что первоначальный `!matches!(RuntimeNotRunning)` классифицировал любой будущий вариант `PointPublishError` как permanent автоматически.
- Заменено на exhaustive `match`: `RuntimeNotRunning` — transient; `InvalidPointId`, `InvalidSourceId`, `UnsupportedSchemaVersion`, `StaleGeneration`, `StaleSequence` — permanent quarantine candidates.
- Теперь добавление нового варианта enum блокирует сборку до явного выбора retry/quarantine semantics. Это fail-closed policy и обязательная защита от незаметного изменения поведения.
- Изменение ограничено Worker telemetry ingress; Host Control, Supervisor ownership, Command/OWN и Station Protocol не затронуты.
- Новый exact-head Rust Linux/Windows, Clippy/rustfmt, C SDK и Core CI должен быть проверен отдельно; до завершения не заявлять PASS для нового HEAD.


## DEV348 — Heartbeat ownership / Worker Data Plane v1 alignment (01.12.2026)

- Decision: process heartbeat is owned only by Rust Supervisor via its Worker lifecycle control stream, distinct from Python Core ↔ Supervisor Host Control IPC and Worker Data Plane. Worker Data Plane v1 no longer defines a HEARTBEAT message; wire kind 4 is reserved and rejected as UnknownKind in Rust and C SDK.
- Worker frame sequence v1 is now telemetry-only. `WorkerSessionGuard` explicitly rejects non-`TELEMETRY_BATCH` frames before sequence preview/commit.
- Linux UDS endpoint no longer admits heartbeat frames. Windows Named Pipe endpoint already admitted only TELEMETRY_BATCH and uses the same strict Rust decoder; kind 4 is rejected before session sequence mutation.
- C SDK kind validation is explicit (HELLO, READY, TELEMETRY_BATCH, ACK, NACK), rather than accepting the full numeric range. The numeric values of remaining kinds are unchanged.
- Added Rust contract test for reserved kind 4, Rust session test for non-telemetry rejection/no sequence mutation, and C SDK encode/decode tests for reserved kind 4.
- Updated `WORKER_DATA_PLANE_V1_RU.md` and `WORKER_SEQUENCE_QUALITY_LOSS_CONTRACT_DEV348_RU.md`.
- This increment does not implement full Quality/Loss Engine, Point Class sampling policy, durable sequence/ACK receipt, WAL/replay, Command Engine/OWN, FBD Scheduler, or Site HA.
- Exact-head CI is pending; no PASS is claimed until GitHub Actions completes for this implementation branch.


## DEV348A — bounded Worker frame-gap observability (01.12.2026)

### Архитектурная сверка
- Изменён только `rust/avic-system-runtime/src/worker_session.rs` — per-Worker session sequence diagnostics.
- Supervisor остаётся владельцем process lifecycle/heartbeat; Host Control IPC и Worker Data Plane не меняются.
- Point/Signal owner остаётся Rust Station Runtime; frame-gap event не меняет Point Quality и не синтезирует `CommLost`.
- Нет command ingress, OWN bypass, FBD/deployment changes или telemetry proxy через Supervisor.
- Counters generation-scoped and bounded: fixed-size scalar counters + one last-gap range; no unbounded event list.

### Реализовано
- `WorkerSequenceDiagnostics` exposes accepted frames, gap events, missing frame count, last accepted sequence and last gap.
- Read-only snapshots are surfaced by both `WorkerUdsEndpointManager::sequence_diagnostics(worker_id)` and `WorkerNamedPipeEndpointManager::sequence_diagnostics(worker_id)`; a not-READY Worker returns an explicit error.
- Counters update only on successful `commit_with_hash`; preview/backpressure does not mutate them.
- Exact duplicate retries do not increment counters.
- Generation advance resets the snapshot for the new generation.
- Added tests for gap accounting, duplicate idempotency, unsupported frame rejection and generation reset.

### Ограничения
- Diagnostics are in-memory only and are not durable across process restart.
- This is Worker/channel-level observability only; it does not infer which points were in missing frames or alter their Quality.
- Point Class / sampling policy, freshness engine, protocol-specific quality mapping and durable WAL/replay remain unimplemented.
- No production driver admission or hardware acceptance is claimed.

### CI status
- New branch HEAD: code commit `e21476e65962a6acf3cbd287b357b39e6c458d37`.
- Exact-head Rust Linux/Windows, formatting, Clippy and full AVIC Core CI: pending; no PASS claimed until GitHub Actions completes.


### DEV348A CI correction — 01.12.2026
- Initial exact-head AVIC Core CI detected only `cargo fmt --check` formatting differences in `worker_session.rs`; unit tests and Clippy were skipped by that job.
- Applied the exact rustfmt layout requested by CI in commit `16601b96ddc457819ed4da115828388e0009fc89`.
- New branch HEAD is expected to trigger a fresh complete CI matrix. Results for the earlier HEAD are not used as acceptance evidence for the corrected HEAD.


### DEV348A endpoint exposure follow-up
- Added read-only per-Worker sequence-diagnostics accessors to Linux UDS and Windows Named Pipe endpoints and their managers.
- Operator UI, exported metrics/alerts and durable storage are still not implemented.
- New branch commits after the initial diagnostics code: `b030ab50c86162dd781f594cbbffb779867427fd` (Linux UDS) and `dce3926d6830abab64d1c7511d06963aa4e078af` (Windows Named Pipe).
- CI must be rerun on the latest branch HEAD; earlier results do not cover these endpoint API changes.


## DEV348B — Point Class / Sampling / Freshness architecture contract (01.12.2026)

- Добавлен draft contract `docs/architecture/POINT_CLASS_SAMPLING_FRESHNESS_CONTRACT_DEV348B_RU.md`.
- Разделены delivery modes: PERIODIC, ON_CHANGE, EVENT_DRIVEN, ON_DEMAND, AGGREGATED.
- Разделены Worker frame sequence, Point publication sequence и native source sequence.
- Установлено, что ON_CHANGE/EVENT_DRIVEN/ON_DEMAND без reaffirmation или subscription lease не становятся stale только из-за отсутствия samples.
- Freshness deadlines должны использовать monotonic clock; source timestamp не подменяется receive timestamp.
- Текущий PointValue v1 quality трактуется как source-reported quality; effective Quality требует versioned schema v2 и отдельной Runtime policy engine.
- Определены compile/load-time fail-closed validation и acceptance vectors.
- Это только design draft; production Point Class registry, PointValue v2, freshness scheduler, protocol mapping и tests не реализованы.
- Кодовые CI результаты PR #87 не являются acceptance этого design-only PR; #87 остаётся отдельной implementation dependency.


## DEV348C — PointValue v2 Source / Effective Quality Contract (01.12.2026)

- Добавлен Draft contract `docs/architecture/POINT_VALUE_V2_SOURCE_EFFECTIVE_QUALITY_CONTRACT_DEV348C_RU.md`.
- Проверен текущий код DEV346: `PointValue v1` имеет единое поле `quality` и enum Good/Uncertain/Bad/CommLost. Это combined legacy field, а не гарантированно source-only quality.
- Исправлена формулировка DEV348B: v1 нельзя losslessly разделить на source/effective во всех случаях; неизвестную provenance нельзя угадывать.
- DEV348C разделяет WorkerSampleV2 (только source-observed fields) и Runtime-owned Canonical PointValueV2 (source_quality + effective_quality + reason/freshness metadata).
- Worker не может назначить Point Class, EffectiveQuality, Runtime deadline или command ownership.
- Определены Quality domains, reason codes, sequence/generation, clocks, acceptance matrix, v1 compatibility/migration and explicit non-claims.
- Это design-only contract; Rust types/codecs, migration, Point Class registry, Freshness Engine, WAL/replay, driver maps and production acceptance are not implemented.


## DEV348D — typed PointValue v2 schema foundation (01.12.2026)

- Добавлен additive Rust module `point_value_v2.rs`, экспортирован через `lib.rs`.
- Существующий `PointValue v1` и его production path не изменялись.
- Добавлены отдельные типы `WorkerSampleV2` (только source-observed fields) и `CanonicalPointValueV2` (Runtime-owned source/effective quality and freshness metadata).
- Добавлены закрытые enum-типы SourceQuality, EffectiveQuality, SourceTimestampQuality, FreshnessState, FreshnessBasis, QualityReason.
- Добавлены bounded identity/status validation, Generation/PointSequence/native sequence/schema checks, timestamp basis/precision/provenance validation, freshness basis consistency, запрет Effective GOOD при source UNKNOWN/UNCERTAIN/BAD или invalid/untrusted timestamp, и требование явной причины для Effective COMM_LOST.
- Добавлены unit tests для schema invariants and fail-closed cases.
- Не добавлены serde wire codec, IPC payload integration, Point Class lookup, freshness scheduler, persistence, history migration или v1 adapter.
- DEV348D is additive type foundation only; it is not production PointValue v2 and does not change current v1 runtime behavior.
- Exact-head Rust Linux/Windows, Clippy/rustfmt and AVIC Core CI pending after branch/PR creation.

- Follow-up added optional native source sequence and explicit source timestamp basis/precision; canonical and Worker envelopes validate these independently from Worker frame and Point sequence.
- Canonical validation also checks that freshness-expiry reason codes are paired with an Expired freshness state; v2 contract now records timestamp basis/precision and native source sequence semantics.
- A static source audit caught and corrected a stale helper name in the Canonical validator before final CI acceptance.


### DEV348D exact-head verification — 01.12.2026
- Code/test HEAD `47f0c60557aaa991ab086f938e1f34db7975eefc`.
- Rust Supervisor CI: Linux PASS (rustfmt, 164 unit tests, Clippy); Windows PASS (Windows Named Pipe helper build, 150 unit tests, Clippy).
- Worker Data Plane C SDK CI: Linux PASS, Windows PASS, ASan/UBSan PASS.
- AVIC Core CI run `46600381353` is still pending with no jobs published; no Core PASS is claimed for this Rust-only increment.
- Earlier attempts exposed and corrected: rustfmt layout; missing native-sequence validation; Clippy's `unnecessary_map_or`; and a Windows Host Control named-pipe test client that did not explicitly request impersonation QoS. The last fix is test-helper-only; production Host Control implementation was not changed by DEV348D.
- Generic AVIC validation accepts native protocol sequence zero (zero-based native counters are valid). Invalid/untrusted source timestamp can be retained with no normalized timestamp value and explicit unknown basis.
- No production v2 codec, Point Class runtime, freshness engine, migration, WAL/replay or driver hardware acceptance is claimed.


## DEV348E — Point Class / monotonic Freshness Evaluator (01.12.2026)

- Добавлен additive Rust module `point_freshness.rs` и экспортирован через `lib.rs`.
- Реализованы PointClassDescriptor, пять delivery modes, sequence semantics, partial-window policy и fail-closed descriptor validation.
- Реализована чистая `evaluate_point_freshness` по injected monotonic tick: PERIODIC, ON_CHANGE with/without reaffirmation, EVENT_DRIVEN subscription lease, ON_DEMAND idle, AGGREGATED.
- Freshness evaluator не мутирует PointValue/EffectiveQuality, не синтезирует CommLost, не использует source timestamp как monotonic tick и не создаёт background timer.
- Deadline arithmetic checked; clock regression и invalid policy отвергаются.
- Добавлены unit tests для Fresh/AtRisk/Expired, no first sample, event silence vs lease, on-change reaffirmation, on-demand idle, aggregated deadline, sequence guarantee, zero intervals, overflow, clock regression и class identity.
- Partial-window policy пока только descriptor metadata; обработка partial windows не реализована.
- Exact-head Rust Linux/Windows, Clippy, C SDK Linux/Windows/ASan+UBSan and AVIC Core CI pending after PR creation.


### DEV348E CI — exact code HEAD `16c50dace5c4079606e1dbc8e6261c0204400820` (01.12.2026)
- Rust Supervisor CI: Linux PASS — 179 tests, rustfmt, Clippy.
- Rust Supervisor CI: Windows PASS — 165 tests, Windows Named Pipe helper build, rustfmt, Clippy.
- Worker Data Plane C SDK CI: Linux PASS, Windows PASS, ASan/UBSan PASS.
- Full AVIC Core CI run `46601005094`: 30 jobs total; 8 completed successfully, 14 in progress, 8 queued; zero failures at this checkpoint. Overall Core CI remains pending.
- No production PointValue v2 integration, EffectiveQuality mutation, timer scheduler, Manifest registry, WAL/replay or hardware driver acceptance is claimed.


## DEV348F — immutable Point Class registry (01.12.2026)

- Добавлен additive Rust module `point_class_registry.rs`, экспортирован через `lib.rs`.
- Registry загружает Point Class descriptors и point bindings из Manifest-derived catalog; вызывающий слой обязан проверить подпись/digest/Artifact ID/Generation до вызова `load_after_manifest_verification`. Сам модуль криптографическую подпись не проверяет.
- Классы адресуются точной парой class_id + immutable class_version; multiple versions могут сосуществовать.
- Binding задаёт point_id + registered source_id + exact class_id/version; duplicate/unknown bindings отвергаются.
- `resolve_sample` валидирует WorkerSampleV2, Generation, point ID, registered source ID и возвращает точный immutable descriptor.
- Worker payload не содержит Point Class ID/version/policy; no default/latest fallback.
- Registry immutable within Generation; обновление должно происходить новым verified Artifact/Generation.
- Добавлены unit tests: exact resolution, duplicate class/binding, unknown version/point, source mismatch, Generation fencing, invalid descriptor/sample.
- Manifest parser/signature verification, atomic activation/rollback, Worker ingress integration, persistence and production PointValue v2 path не реализованы.
- Exact-head Rust Linux/Windows, C SDK Linux/Windows + ASan/UBSan and full AVIC Core CI pending after PR creation.


## DEV348G — Point Quality decision policy (01.12.2026)

- Добавлен additive Rust module point_quality_policy.rs, экспортирован через lib.rs.
- Добавлен QualityReason::FreshnessAtRisk.
- decide_effective_quality — pure mapping source quality + source timestamp quality + freshness state/basis → EffectiveQuality/QualityReason.
- Зафиксирован приоритет: EXPIRED → COMM_LOST; source BAD → BAD; source UNCERTAIN/UNKNOWN → UNCERTAIN; invalid/untrusted source timestamp → UNCERTAIN; AT_RISK → UNCERTAIN; GOOD допускается только при source GOOD и отсутствии degrading evidence.
- Missing source timestamp сам по себе не ухудшает качество; UNKNOWN не повышается до GOOD.
- evaluate_sample_quality связывает WorkerSampleV2 с точным Manifest-resolved Point Class через Registry, проверяет Generation и вызывает monotonic Freshness Evaluator.
- Добавлены unit tests по таблице решений, приоритетам, timestamp quality, state/basis consistency, registry resolution и Generation fencing.
- Модуль не мутирует CanonicalPointValueV2 и не реализует stateful transitions, source timestamp age, protocol status maps, loss engine, diagnostics persistence/WAL, timers, alarms, OWN interlock или driver hardware acceptance.
- Exact-head Rust Linux/Windows, C SDK Linux/Windows + ASan/UBSan and full AVIC Core CI pending after PR creation.


## DEV348H — bounded Point Sequence tracker (01.12.2026)

- Добавлен additive Rust module point_sequence_tracker.rs, экспортирован через lib.rs.
- Реализован Generation-scoped bounded cursor map point_id → last accepted point_sequence; capacity ограничена числом Manifest point bindings.
- SequenceSemantics разрешается только из Point Class Registry.
- MonotonicOnly: strict increase; numeric gaps diagnostic-only, loss is not inferred.
- ContiguousExpected: after first accepted sample, positive gap is confirmed point-sample loss; current valid sample is accepted and cursor advances.
- Duplicate/out-of-order samples rejected without cursor mutation.
- Worker frame sequence, Point sequence and native source sequence remain independent.
- Added tests for arbitrary initial sequence, monotonic-only gaps, contiguous gaps, cursor advancement, duplicates, out-of-order, registry Generation fencing and tracker/registry Generation mismatch.
- No persistence/WAL/replay, QualityReason mapping, EffectiveQuality mutation, CommLost synthesis, native sequence interpretation, failover cursor transfer or production ingress integration.
- Exact-head Rust Linux/Windows, C SDK Linux/Windows + ASan/UBSan and full AVIC Core CI pending after PR creation.


## DEV348I — Point Sequence gap → Quality policy (01.12.2026)

- Добавлен QualityReason::PointSequenceGap.
- Added decide_effective_quality_with_sequence and evaluate_sample_quality_with_sequence; they combine Registry-resolved Point Class, monotonic Freshness evaluation and Generation-scoped Point Sequence Tracker.
- Freshness is evaluated before the tracker mutates its cursor; invalid/stale Generation or freshness errors do not advance cursor.
- Confirmed ContiguousExpected gap maps GOOD to UNCERTAIN / PointSequenceGap, never COMM_LOST.
- MonotonicOnly numeric gap remains diagnostic-only and does not degrade quality.
- Priority remains EXPIRED→COMM_LOST, source BAD→BAD, source UNCERTAIN/UNKNOWN→UNCERTAIN, invalid/untrusted timestamp→UNCERTAIN, confirmed sequence gap→UNCERTAIN, AT_RISK→UNCERTAIN.
- Added integration-style tests for confirmed contiguous loss and monotonic-only numeric gap.
- No stateful transition persistence, last-valid value, retransmission/replay, native sequence policy, durable cursor checkpoint, failover transfer, alarm delivery or production ingress integration.
- Exact-head Rust Linux/Windows, C SDK Linux/Windows + ASan/UBSan and full AVIC Core CI pending after PR creation.

## DEV349A — Durable Worker Ingress Journal contract (01.12.2026)

- Added architecture contract for WAL framing, durable receipt, idempotency, atomic batch commit, replay, checkpoint, compaction, retention, corruption and storage failure behavior.
- Preserved Worker Data Plane v1.0 ACK semantics as volatile in-memory ingress admission; durable ACK requires an explicitly versioned protocol extension and C/Rust golden-vector review.
- Stable idempotency identity excludes correlation_id and binds Station + Worker + Generation + frame sequence + payload digest.
- Durable ACK ordering is append → OS durable flush → atomic in-memory publish → ACK; no ACK before successful flush.
- Defined torn-tail handling, fail-closed full-record corruption, single-writer lock, disk-full backpressure and no silent volatile fallback.
- Defined monotonic-clock rebase requirements after restart and separation from command journal/physical command replay.
- No WAL codec/filesystem writer, durable ACK, checkpoint, replay or production persistence is implemented in DEV349A.

## DEV349B — WAL record codec and bounded scanner (01.12.2026)

- Added Rust module ingress_journal.rs; it is now nested as station_runtime::ingress_journal to enforce Station Runtime ownership and is not a top-level Supervisor export.
- Implemented fixed 100-byte big-endian WAL header, TelemetryBatchCommit kind, bounded identity/payload/record fields, payload SHA-256 and full-record SHA-256 trailer.
- Implemented strict encode/decode with fail-closed version/kind/flags/length/identity/index/generation/sequence/digest validation.
- Added bounded concatenated-record scanner with contiguous commit-index enforcement, record-count ceiling, complete-record corruption failure and explicit incomplete-tail reporting.
- Added fixed byte-for-byte golden vector and tests for roundtrip, payload/header tamper, truncation, length mismatch, unknown version/kind/flags, identity validation, payload ceiling, multiple records, commit-index gap, partial tail and full-record corruption.
- Module is filesystem-free: no append, flush, lock, truncate, checkpoint, replay, durable receipt or ACK semantics.
- Exact-head Rust Linux/Windows, C SDK Linux/Windows + ASan/UBSan and full AVIC Core CI pending after PR creation.


### DEV349B exact-head CI correction — 01.12.2026

- Initial Rust Supervisor CI run `46606427929`: Linux and Windows formatting/tests passed; Clippy failed on both platforms due to `unnecessary_lazy_evaluations` in the checked-length overflow mapping in `ingress_journal.rs`.
- Corrected `ok_or_else` to `ok_or`; no runtime semantics, error policy, WAL format, ownership or ACK behavior changed.
- Correction commit: `50de49497e504ca112e455c42685da9fa6da8725`.
- Exact-head Rust Linux/Windows CI, C SDK Linux/Windows + ASan/UBSan and full AVIC Core CI must rerun and pass before DEV349B is considered merge-ready.
- Architecture recheck: WAL codec remains owned by Rust Station Runtime; Supervisor remains process-lifecycle-only; Worker Data Plane v1.0 remains volatile; no Python WAL ownership, telemetry proxy, command journal or physical command replay added.


### DEV349B exact corrected-head CI — `8d9a40b99b52437796dae79722bd4bc87d0899a6` (01.12.2026)

- Rust Supervisor CI run `46606929225`: Linux PASS (format, Rust tests, Clippy); Windows PASS (Named Pipe helper build, format, Rust tests, Clippy).
- Worker Data Plane SDK CI run `46606929425`: Linux PASS; Windows PASS; ASan + UBSan PASS.
- AVIC Core CI run `46606929257`: queued/pending at this checkpoint; full Core CI is NOT claimed.
- These results are for exact corrected HEAD `8d9a40b99b52437796dae79722bd4bc87d0899a6`.
- Architecture Gate check is not present in the current PR #97 check-run set. PR body now contains the required architecture review sections/checks, but automated gate execution must be restored/verified for this stacked PR base before merge.
- No filesystem durability, durable ACK, replay, checkpoint, compaction, production or hardware acceptance is claimed.


## 2026-12-01 — Нормативная архитектура 30.11 и DEV349A–C checkpoint

### Архитектура и обязательные проверки
- Добавлен нормативный `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md` с утверждённой 30.11.2026 моделью: Python AVIC Core Engineering Plane → Project Store/Compiler → Station Artifacts → Deployment Manager → Rust Supervisor + Rust Station Runtime.
- Добавлен `ARCHITECTURE_CHANGE_GATE_RU.md`; Architecture Gate проверяет наличие ADR, обязательные архитектурные маркеры, C-only/KNX language policy test и обязательные PR review пункты.
- Проверка driver language policy усилена: KNX/XKNX — единственный Python protocol exception; BACnet/IP, Modbus TCP/RTU и MQTT — C engines; новые протоколы должны идти в C.
- KNX target: отдельный Python/xknx Adapter Host/runner profile; Rust Supervisor владеет его process lifecycle отдельно от Native C Worker Host. Python DriverManager — только catalog/configuration/inventory, не process owner. Старый in-process `knx_adapter.py` с прямым доступом к Python Core Point Runtime — transitional LEGACY, не production target.
- High-frequency Data Plane — binary, bounded и authenticated напрямую C Worker / KNX Adapter Host ↔ Rust Station Runtime. Rust Supervisor не проксирует telemetry. Linux UDS и Windows Named Pipes — platform adapters; Shared Memory/zero-copy требуют отдельной acceptance.
- Fencing связывает process identity, Station/Worker scope, Artifact ID, Generation и monotonic Epoch/session/sequence. Если устройство не поддерживает remote fencing, уже отправленный пакет нельзя отозвать: неопределённый результат — OUTCOME_UNKNOWN, physical readback и reconciliation, без blind replay.
- FBD сохраняет stable Block ID/type/state schema, Artifact dependencies и явную migration policy; state snapshot/compatibility/migration проверяются до activate. Имена PRESERVE_COMPATIBLE / MIGRATE / RESET_DECLARED остаются provisional schema vocabulary до acceptance соответствующей Artifact schema.

### CI checkpoint — точные HEAD и ограничения
- PR #96 HEAD `60b5b43729512db842ec3b086e292688cdff0d6f`: Architecture Gate `46614008650` PASS; Worker Data Plane SDK CI `46614008447` PASS; AVIC Core CI `46614008572` PENDING.
- PR #97 HEAD `b33674df386bcc304b55b38eac8076a75fd38e47`: Architecture Gate `46614041581` PASS; Worker Data Plane SDK CI `46614041749` PASS; Rust Supervisor CI `46614041653` IN PROGRESS; AVIC Core CI `46614041580` PENDING.
- PR #98 HEAD `136dc1c31faf30ce5afdf4949c9fc6c397ceecc3`: Rust Linux/Windows, C SDK Linux/Windows + ASan/UBSan and Architecture Gate previously passed on code HEAD `7f675a439c79911b0046154162e2281759d726fc`; exact current HEAD has no completed CI evidence; AVIC Core CI remains pending.
- DEV349B WAL codec/scanner is filesystem-free and nested under `station_runtime::ingress_journal`; it does not prove a separate production Station Runtime process boundary.
- DEV349C currently contains the file-store contract and 180-byte `AVICJNL1` header codec only. File writer, exclusive OS lock, streaming file recovery, torn-tail truncation, append/durable flush, ACL/reparse hardening and directory-entry durability are NOT implemented.
- Worker Data Plane v1.0 ACK remains VOLATILE_ACCEPTED. No durable ACK, Point/Sequence atomic publish, idempotency table, checkpoint/compaction, production durability or hardware acceptance is claimed.

### Следующий технический этап
1. Complete exact-head Linux/Windows Rust and C SDK CI plus AVIC Core CI for the current stack.
2. Implement Station Runtime-owned secure file open and exclusive OS lock; verify Unix owner/mode/no-follow and Windows reparse/ACL contract.
3. Implement bounded one-record-at-a-time recovery; only incomplete final tail may be truncated, complete corruption must fail closed unchanged.
4. Implement append + platform durable flush, poison-on-write/flush failure and explicit file/directory durability semantics.
5. Add lock contention, reopen, torn-tail, corruption, Station mismatch, limits, short-write/flush injection and Windows/Linux acceptance.
6. Keep ACK v1.0 VOLATILE_ACCEPTED; durable receipt remains a later DEV349D/F contract.
