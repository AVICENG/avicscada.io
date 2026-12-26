# AVIC Worker Data Plane v1.0 — framing contract

Статус: **реализованы framing/validation foundation и локальная модель изолированных per-Worker telemetry lanes; межпроцессный transport и payload codec не реализованы**. Версия major 1, minor 0. Область: C Native Worker ↔ Rust Station Runtime. Не относится к Rust Supervisor Host Control IPC и Station-to-Station Protocol.

## 1. Владение и границы

- C Worker владеет только протокольным I/O и собственным состоянием соединения с устройством.
- Rust Station Runtime владеет canonical Point/Signal state, quality, generation/sequence acceptance и дальнейшей публикацией.
- Rust Supervisor владеет только OS lifecycle Worker и watchdog; он не проксирует telemetry frames и не является hot-path broker.
- В DEV346 нет физического command dispatch. v1.0 framing не разрешает Worker самостоятельно отправлять физические команды через этот канал.
- Канал должен быть аутентифицирован средствами локального транспорта/OS ACL. worker_id — идентификатор для сопоставления с доверенным Registry, не самостоятельная аутентификация.

## 2. Wire frame

Все целочисленные поля — unsigned big-endian. Заголовок фиксирован 108 байт; затем ровно payload_length байт. Потоковые транспорты обязаны сначала прочитать полный заголовок, проверить длину и deadline, затем прочитать payload. Нельзя выделять память по длине до проверки максимума.

| Offset | Size | Поле |
|---:|---:|---|
| 0 | 4 | magic = AVWK (0x4156574B) |
| 4 | 2 | protocol_major = 1 |
| 6 | 2 | protocol_minor = 0 |
| 8 | 2 | header_size = 108 |
| 10 | 2 | message_kind |
| 12 | 4 | flags; в v1.0 только 0 |
| 16 | 4 | payload_length |
| 20 | 64 | worker_id, ASCII [A-Za-z0-9._:-], NUL padded |
| 84 | 8 | station_generation |
| 92 | 8 | sequence |
| 100 | 8 | correlation_id |

Максимальный payload одного frame: 1 MiB. Принимающая сторона должна дополнительно иметь общий byte budget, frame-rate budget, read deadline и backpressure; MAX_PAYLOAD не является разрешением на неограниченное число одновременных буферов.

## 3. Message kinds

| Kind | Направление | Назначение |
|---:|---|---|
| 1 HELLO | Worker → Runtime | Идентификация Worker при установлении канала; generation может быть 0 |
| 2 READY | Worker → Runtime | Worker готов к передаче; generation обязателен |
| 3 TELEMETRY_BATCH | Worker → Runtime | Пакет телеметрических samples; generation и sequence обязательны |
| 4 RESERVED | — | Зарезервировано; Worker Data Plane v1 обязан отклонять kind 4 |
| 5 ACK | Runtime → Worker | Подтверждение конкретного correlation_id |
| 6 NACK | Runtime → Worker | Отказ конкретного запроса/кадра с correlation_id |
| 7 APP_REQUEST_1 / 8 APP_RESPONSE_1 | Worker ↔ Runtime | Первая application-defined RPC extension pair; payload schema принадлежит приложению |
| 9 APP_REQUEST_2 / 10 APP_RESPONSE_2 | Worker ↔ Runtime | Вторая application-defined RPC extension pair; payload schema принадлежит приложению |

Кадры 7–10 — нейтральные extension slots общего транспорта. Их числовые значения, framing, sequence и correlation проверяются SDK; семантику payload и распределение слотов определяет application layer. В `worker-data-plane-v1` запрещены имена и ветвления по BACnet/Modbus/KNX. Текущий BACnet Worker использует пары 7/8 для Server RPC и 9/10 для COV settlement; это назначение находится в BACnet publisher/runtime adapter, а не в общем протоколе.

Process heartbeat не передаётся по Worker Data Plane: единственный владелец process heartbeat/watchdog — Rust Supervisor через свой Worker lifecycle control stream (не Python Core ↔ Supervisor Host Control IPC и не Worker Data Plane). Data Plane health наблюдается по аутентифицированным соединениям, telemetry admission и freshness конкретных точек; эти сигналы не заменяют процессный watchdog. Kind 4 зарезервирован и отклоняется одинаково в Rust и C SDK.

ACK подтверждает только атомарное помещение полного TELEMETRY_BATCH в bounded Worker ingress lane и commit frame sequence. NACK сообщает об отказе payload decode/admission. ACK не подтверждает публикацию в Point Runtime, запись в Historian, выполнение команды или физический readback. Команды и их ACK/Readback будут определены отдельно через Command Engine / OWN.

## 4. Generation, sequence, identity

- Worker ID должен совпасть с доверенной записью Registry и ожидаемым station binding; строка в frame не создаёт доверие.
- Все сообщения, кроме начального HELLO, должны иметь ненулевой station_generation.
- Generation должен совпасть с активным разрешённым поколением Worker/Station; старое поколение отвергается.
- Только TELEMETRY_BATCH имеет ненулевой frame sequence в Data Plane v1. Приёмная сторона проверяет монотонность в пределах Worker/generation и отдельно учитывает gaps/duplicates.
- Перезапуск Worker или смена владельца требует нового generation; старый процесс не должен быть способен публиковать данные с новым generation только изменив поле в пакете. Выдача/привязка generation — ответственность доверенного runtime/session handshake, не самого C Worker.
- correlation_id связывает ACK/NACK с запросом; он не заменяет sequence и generation.

## 5. Совместимость и fail-closed

- Неизвестный major, kind, flags, некорректный header size, identity, generation, sequence, payload size или длина frame — reject.
- Minor выше поддерживаемого — reject до согласования расширения.
- Неизвестные поля нельзя трактовать как безопасные defaults.
- Никакой fallback на Host Control IPC или прямой путь к PointStore в обход Station Runtime.
- Ошибка/таймаут канала переводит Worker channel в деградированное состояние; quality mapping и COMM_LOST переходы будут частью payload/session state contract.
- Transport reconnect не даёт старому Worker право на публикацию: повторная регистрация, generation и sequence continuity проверяются заново.

## 6. Что реализовано в коде сейчас

- rust/avic-system-runtime/src/worker_contract.rs: constants, message kinds, 108-byte header parser/validator, fail-closed checks.
- rust/avic-system-runtime/include/avic_worker_data_v1.h: C layout/constants header; integer encoding must be explicit big-endian, not raw host struct write.
- Unit tests cover valid frame, truncation/magic, version/kind/flags, length/payload ceiling, worker identity, generation/sequence, message shape and correlation.

## 7. Что ещё НЕ реализовано

- Windows Named Pipe Worker Data Plane endpoint with TokenUser/ACL identity binding and Windows acceptance; Linux-only UDS endpoint is implemented as a bounded one-frame slice but is not yet integrated with Supervisor Registry;
- C SDK encode/decode helpers and compile-time cross-language golden-vector test;
- typed telemetry payload schema/codec and mapping into PointValue;
- runtime-issued session generation and registry capability binding;
- per-session sequence/gap/duplicate state and replay protection;
- end-to-end transport backpressure, authenticated concurrent frame buffers, quarantine/dead-letter; fairness exists only in the in-process per-Worker lane scheduler and is not yet proven end-to-end;
- ACK/NACK payload/status semantics and delivery durability;
- command channel, OWN, leases, fencing, physical ACK/readback;
- integration tests with real C Worker, crash/reconnect and hostile frames;
- production evidence collection and Supervisor-to-admission approval flow (the admission API currently fails closed but has no automatic evidence provider).

Не подключать production C Workers к этому framing foundation, пока не реализованы payload codec, OS-authenticated transport, generation/session binding и acceptance tests.

## 8. Обязательная изоляция каналов и проверка каждого драйвера

Общее PointValue schema и общий IPC/Data Plane envelope — нейтральные контракты, а не указание на единый язык реализации драйверов. BACnet/IP и BACnet MS/TP остаются C protocol Workers под управлением Rust Supervisor. Modbus TCP/RTU и все остальные драйверы (включая KNXnet/IP, MQTT, SNMP, OPC UA и Siemens S7) реализуются на Rust; новые C Workers для них не добавляются. C SDK этого раздела предназначен для BACnet Worker, а не для переноса остальных драйверов в C. Для каждого активного драйвера сохраняются отдельные generation/session fences, bounded ingress и изоляция ошибок. Python DriverManager и Python fallback запрещены.

Обязательные правила для каждого Driver Instance / Worker:
- отдельная аутентифицированная IPC session/channel, привязанная к trusted Worker Registry и OS process identity;
- отдельная bounded ingress lane, собственные max_items/max_bytes, sequence/generation state, health, counters и backpressure;
- source_id жёстко связан с зарегистрированным Worker; Worker не может публиковать данные под идентичностью другого источника;
- независимые read/write deadlines, retry/backoff, reconnect и circuit-breaker state на стороне драйвера;
- планировщик Station Runtime обслуживает lanes справедливо (round-robin или эквивалент с доказанной bounded fairness); одна перегруженная/зависшая/ошибочная lane не должна задерживать соседние;
- отдельный per-Worker бюджет не отменяет общий Station ceiling: global cap применяется дополнительно и предсказуемо;
- отказ, переполнение, malformed frame, sequence gap/duplicate и reconnect одного Worker изолируются и диагностируются, не сбрасывая очереди и состояние других Workers;
- команды, OWN, leases и control events не помещаются в telemetry lanes и имеют отдельный non-lossy путь.

### Обязательный Driver Admission Gate — без исключений

Ни один драйвер не допускается к production enablement без собственного admission и acceptance gate. Для BACnet C Worker обязательны C SDK, OS process identity, generation/session fencing, quality и fault-isolation проверки из этой матрицы. Для Modbus TCP/RTU и остальных Rust-драйверов применяются соответствующие Rust release, security, runtime и protocol tests; создавать для них C Workers ради повторного использования этого SDK запрещено. Существующий legacy KNX C Worker не является целевой архитектурой и не должен расширяться или включаться как production-драйвер; его регрессионный CI не меняет Rust ownership policy. Python/xknx legacy path остаётся NON-EXECUTING и не может быть fallback. Для BACnet C Worker действует следующая acceptance matrix:

1. Registry binding: уникальные Worker ID, Station/Driver Instance binding и source_id; frame identity не считается аутентификацией.
2. OS isolation: отдельная transport session и проверка OS peer identity / Named Pipe token+ACL.
3. Resource isolation: per-Worker item/byte/frame-rate limits и отдельный station-wide ceiling.
4. Fairness: flood/slow-reader/failing-worker тест доказывает, что другой Worker продолжает получать bounded service.
5. Fault isolation: crash, hang, malformed payload, timeout, reconnect и queue overflow одного Worker не повреждают соседние lanes.
6. Ordering: sequence monotonicity, duplicate/gap detection, stale generation rejection и корректное восстановление session.
7. Quality semantics: явное mapping protocol errors/timeouts/invalid data в canonical PointQuality; неизвестные состояния не угадываются.
8. Lifecycle: старт/остановка/перезапуск/quarantine выполняются Supervisor без второго владельца того же процесса.
9. Observability: отдельные counters, queue depth/bytes, latency, last-good timestamp, quality и причины деградации доступны по каждому Worker.
10. Architecture + tests: обязательная сверка по этому gate, контрактам и acceptance tests включена в CI; отсутствие теста трактуется как NOT PASSED.

Проверка выполняется для каждого Worker/драйвера отдельно, даже если несколько экземпляров используют один и тот же протокол и общий бинарный адаптер. Общий тест библиотеки протокола не заменяет тест каждого типа Worker и его конфигурационного профиля.

### Что теперь реализовано локально

Файл rust/avic-system-runtime/src/worker_ingress.rs добавляет:
- явную регистрацию Worker и фиксированную привязку source_id;
- отдельную очередь, item/byte budget и статистику для каждого Worker;
- отдельный общий Station ceiling поверх per-Worker budgets;
- reject-newest без вытеснения уже принятых samples;
- round-robin обслуживание одной записи за вызов;
- сохранение отклонённого head только в его lane с продолжением обслуживания остальных Workers;
- hard ceilings на число Workers и размеры очередей.

Старый PointIngress оставлен только как single-source/local primitive и явно запрещён для multiplexing нескольких Workers; multi-Worker путь обязан использовать WorkerIngressHub. Это локальный single-writer scheduling foundation. Это **не** отдельные OS IPC endpoints, не OS-аутентификация, не C SDK и не end-to-end backpressure. Поэтому production Worker admission gate пока НЕ пройден ни одним драйвером.
## 9. Linux UDS transport — первый OS-authenticated endpoint

Добавлен `rust/avic-system-runtime/src/worker_uds.rs` (только `target_os=linux`):
- отдельный Unix-domain socket endpoint на один Worker ID;
- endpoint закреплён за ожидаемыми PID/UID/GID, получаемыми через Linux `SO_PEERCRED` из kernel;
- `worker_id` из frame сверяется с Worker ID конкретного endpoint; поле frame не считается аутентификацией;
- header читается отдельно, payload length проверяется до выделения payload buffer (лимит 1 MiB), затем валидируется полный Worker Data Plane frame;
- read timeout ограничен и задаётся отдельно на endpoint;
- endpoint удаляет собственный socket path при уничтожении объекта;
- bind отклоняет socket path вне Host-owned private parent directory (UID текущего Host и отсутствие group/other permissions); проверка symlink_metadata не принимает symlink вместо каталога.

Тесты добавлены для успешного подключения ожидаемого процесса и отклонения frame с чужим Worker ID.

Ограничения Linux UDS slice: endpoint принимает один frame за вызов и не реализует long-running accept loop, multi-frame session, write path, rate limiting, per-Worker reconnect manager, session nonce/replay cache или интеграцию с Supervisor Registry. Ожидаемый PID должен быть обновлён при контролируемом перезапуске Worker; автоматическое переиспользование старого PID запрещено. Родительский runtime directory должен быть заранее создан доверенным Host, принадлежать Host UID и иметь mode 0700 или строже; Worker не должен иметь возможности менять каталог. Нельзя считать этот slice завершённой IPC интеграцией.

Windows Named Pipe transport с проверкой TokenUser/ACL остаётся отдельной обязательной реализацией; Linux UDS не закрывает Windows acceptance.
## 10. Программный запрет регистрации Worker без допуска

Добавлен `rust/avic-system-runtime/src/driver_admission.rs`.
- `DriverAdmissionGate::evaluate()` формирует approval только для конкретного Worker ID и DriverProtocol.
- Десять независимых evidence обязательны: registry binding, OS-authenticated channel, resource isolation, fairness, fault isolation, sequence/generation, quality mapping, exclusive lifecycle, observability и CI acceptance.
- При отсутствии хотя бы одного evidence возвращается `MissingEvidence` со списком непрошедших пунктов.
- `DriverAdmissionApproval` имеет закрытые поля и не может быть сконструирован внешним кодом напрямую.
- `WorkerIngressHub::register_worker()` теперь принимает только `DriverAdmissionApproval`; свободная регистрация Worker по строковому ID удалена.
- Approval привязан к одному Worker ID и протокольному профилю; прохождение проверки одним драйвером не переносится на другой экземпляр.

Это admission enforcement boundary, а не утверждение, что evidence уже получены. Тестовые fixtures могут создавать синтетический полный evidence только внутри unit tests. В production evidence должны поступать от реальных OS transport, Registry, runtime наблюдаемости и точного CI acceptance; вручную выставлять true без проверяемого результата запрещено.
Дополнительный fail-closed инвариант: поля `DriverAdmissionEvidence` приватны. В production API пока нет публичного способа вручную выставить evidence в `true`; тестовый factory с полным набором evidence скомпилирован только при `cfg(test)`. Пока не появятся доверенные evidence providers, production-код не сможет получить approval и зарегистрировать Worker в WorkerIngressHub. Это намеренный запрет на преждевременный допуск, а не временная настройка.
## 11. Per-Worker generation и replay guard

Добавлен `worker_session.rs` и guard подключён непосредственно к Linux UDS ingress:
- session guard закреплён за Worker ID и generation, заданными доверенным Host при bind;
- кадр с другим Worker ID или generation отклоняется;
- sequence обязан строго возрастать; duplicate/out-of-order отклоняются;
- sequence gap не скрывается: кадр принимается с явным `SequenceGap { first_missing, last_missing }` для диагностики потери данных;
- переход на новое generation разрешён только строго вверх и сбрасывает sequence; кадры предыдущего поколения остаются fenced out;
- Linux UDS принимает в этом срезе только TELEMETRY_BATCH, не handshake/control kinds и не зарезервированный kind 4.

Тесты worker_session проверяют монотонность, gap, replay, identity, stale generation и reset. UDS integration test проверяет replay rejection между разными соединениями. Это защищает один Worker session; durable session journal, replay persistence после Host restart и sequence reconciliation с Worker registry ещё не реализованы.
## 12. Typed telemetry payload codec and canonical quality mapping

Добавлен `worker_payload.rs` с strict JSON codec для TELEMETRY_BATCH v1:
- payload schema_version обязателен и должен быть ровно 1;
- каждый item содержит point_id, value, explicit quality и per-point sequence;
- допустимые quality mapping только GOOD → Good, UNCERTAIN → Uncertain, BAD → Bad, COMM_LOST → CommLost; неизвестная строка отклоняется;
- source_id, generation, receive_timestamp_ns и server_timestamp_ns инжектируются доверенным ingress; Worker не может передать или подменить эти поля;
- source_timestamp_ns сохраняется только если передан корректным положительным числом; отсутствие остаётся None;
- неизвестные поля отклоняются, batch ограничен 4096 items и общей frame payload ceiling 1 MiB;
- status_flags проверяется на u32 range.

Это codec и canonical mapping foundation. Он пока не подключён к WorkerIngressHub/PointStore end-to-end; источник времени и source_id должен передаваться только от доверенного Host/Registry. Команды и OWN не представлены этим codec.
## 13. Связка Linux UDS → strict codec

`WorkerUdsEndpoint` теперь принимает `source_id` из доверенной конфигурации Host при bind и предоставляет `receive_telemetry_batch(receive_ns, server_ns)`: после kernel PID/UID/GID authentication, Worker ID check, generation/sequence guard и frame validation он декодирует TELEMETRY_BATCH через strict codec. Декодер получает source_id из endpoint, generation из проверенного frame и timestamps от Host caller; Worker payload не может подменить эти значения.

Добавлен Linux integration test на реальный UDS socket: frame проходит kernel peer validation, затем payload decoding и получает Host-bound source_id/generation. Это завершает локальный one-frame receive/decode slice, но не полный Worker loop: ещё нет Supervisor Registry/PID lifecycle integration, постоянной session loop, enqueue/publish автоматизации, reconnect/backpressure и Windows transport.

## Атомарный приём телеметрических batch в Worker lane

- Добавлен `WorkerIngressHub::enqueue_batch`: один декодированный batch принимается целиком либо отклоняется целиком.
- До изменения очереди проверяются все point IDs, привязка каждого source_id, индивидуальные item/byte лимиты Worker и общий бюджет станции.
- При превышении любого лимита или ошибке источника ни одна точка из batch не попадает в очередь; частичный batch запрещён.
- Это гарантирует атомарность admission в локальную очередь, но не end-to-end delivery: ACK/NACK, повторная передача и durable queue ещё не реализованы. До появления подтверждения приёма транспорт не может обещать отсутствие потерь при разрыве соединения.


Дополнение к реализации batch admission: число элементов партии предварительно ограничивается доступным per-Worker item budget до выделения временного буфера; сериализация значения выполняется один раз на элемент, а подготовленные записи коммитятся в очередь только после полной проверки. Пустая партия отклоняется явно. Добавлены проверки station-wide item budget и empty batch.


Дополнение к реализации batch admission: число элементов партии предварительно ограничивается доступным per-Worker item budget до выделения временного буфера; сериализация значения выполняется один раз на элемент, а подготовленные записи коммитятся в очередь только после полной проверки. Пустая партия отклоняется явно. Добавлены проверки station-wide item budget и empty batch.

## 14. Transactional delivery и backpressure retry semantics

`WorkerIngressHub::enqueue_batch()` добавлен как atomic batch admission: сначала проверяются все point IDs, source bindings, per-Worker item/byte limits и Station-wide budgets; только после успешной полной проверки все элементы добавляются в lane. Частичный приём одного telemetry frame запрещён.

Linux UDS sequence guard теперь разделяет preview и commit. `receive_and_enqueue()` выполняет OS authentication → frame validation → generation/sequence preview → strict payload decode → atomic Worker lane enqueue → sequence commit. Если lane или общий budget переполнен, batch не принимается и sequence не фиксируется: Worker может повторить тот же frame после backpressure recovery. Повторный кадр после успешного enqueue будет отклонён как replay.

Это transactional receive/enqueue foundation, но подтверждение ACK/NACK на проводе, durable delivery journal, sender-side retry policy и end-to-end backpressure signals ещё не реализованы. До появления ACK нельзя заявлять подтверждённую доставку Worker-у; пока действует только локальная retry-safe последовательность на стороне Host.

## Защита от poison batch

Декодер телеметрии отклоняет повторяющийся `point_id` внутри одного batch до помещения данных в Worker lane. Иначе две записи одного point с конфликтующими sequence могли бы привести к тому, что вторая запись постоянно отвергается Point Runtime и остаётся в голове FIFO. Batch с дубликатами не принимается частично; frame sequence не фиксируется, поэтому Worker может исправить и повторить тот же frame sequence.


## 15. Delivery ACK/NACK на Linux UDS — первый wire-level receipt

`WorkerUdsEndpoint::receive_and_enqueue()` теперь отвечает на том же аутентифицированном UDS соединении после обработки одного telemetry frame:

- `ACK` отправляется только после атомарного приёма полного batch в индивидуальную Worker lane и фиксации frame sequence.
- `NACK` отправляется для полностью прочитанного и аутентифицированного telemetry frame, если strict payload decode или admission batch завершились отказом.
- Ответ повторяет Worker ID, Station Generation, sequence и correlation ID запроса; `ACK` имеет пустой payload.
- `NACK` содержит двухбайтовый big-endian код: `1` — lane full/backpressure, `2` — payload rejected, `3` — прочий admission rejection.
- Для `TELEMETRY_BATCH` correlation ID обязателен и не может быть нулевым. Worker должен сопоставлять ответ с исходным batch по correlation ID.
- Write deadline ответа ограничен тем же endpoint I/O timeout. Неподтверждённая или оборванная запись ответа возвращает транспортную ошибку; это не отменяет уже принятую в lane партию.

Семантика `ACK` намеренно узкая: это подтверждение локального admission в Host ingress lane, а не публикации в Point Runtime, не выполнения команды, не записи в Historian и не readback физического устройства. Команды/OWN остаются вне этого telemetry протокола.

Ограничения, которые остаются открытыми:
- ACK/NACK реализованы только для Linux UDS one-frame connection; Windows Named Pipe transport и C Worker SDK отсутствуют.
- Нет durable delivery journal и sender-side retry/backoff реализации.
- Нет durable idempotency receipt cache: если batch принят, но ACK потерян при разрыве соединения, повтор с тем же sequence пока будет отвергнут replay guard. До реализации dedup/recovery semantics нельзя обещать exactly-once delivery.
- Непрочитанные/неаутентифицированные/структурно некорректные кадры не получают NACK; ответ нельзя отправлять до подтверждения kernel peer identity и безопасной корреляции.
- CI и Linux/Windows OS acceptance должны пройти на точном HEAD; добавление тестов не считается доказательством их выполнения.


## 16. Supervisor-owned Worker endpoint lifecycle (Linux UDS)

`WorkerUdsEndpointManager` связывает каждый telemetry endpoint с фактическим process identity, полученным из Rust `WorkerSupervisor`:

- `WorkerRuntimeBinding` содержит Worker ID, PID из управляемого OS child handle, монотонный generation и lifecycle state.
- Endpoint создаётся только для `READY` Worker с живым PID и действующим индивидуальным `DriverAdmissionApproval`.
- Повторная сверка того же PID + generation не пересоздаёт endpoint.
- Изменение PID или generation закрывает прежний endpoint и создаёт новый.
- Выход из `READY` закрывает endpoint; `stop_with_worker_data_plane`, `restart_if_exited_with_worker_data_plane` и `stop_all_with_worker_data_plane` снимают endpoint синхронно.
- `watchdog_tick_with_worker_data_plane` сначала выполняет обычный Supervisor watchdog cycle, затем сверяет endpoint registry с каждым зарегистрированным Worker.
- Ошибка чтения Supervisor binding приводит к немедленному снятию endpoint (fail-closed), а не к сохранению старого PID.

Manager не запускает и не останавливает процессы: это остаётся исключительной обязанностью Supervisor. Он управляет только телеметрическим UDS ingress. Host должен использовать combined watchdog API и lifecycle-aware stop/restart wrappers; вызов старого `watchdog_tick()` без сверки не обслуживает endpoint registry. Linux peer UID/GID пока соответствуют текущему Host account, поскольку Worker наследует его при запуске. Windows Named Pipe Worker Data Plane не реализован.


## Идемпотентный повтор telemetry frame при потере ACK

Для последнего принятого TELEMETRY_BATCH endpoint теперь распознаёт повтор с теми же `station_generation + sequence + correlation_id`. Если первоначальный пакет уже полностью помещён в ingress lane, но ACK потерялся, повтор получает ACK без повторного enqueue. Это закрывает дублирование телеметрии при обычном retry после потери подтверждения.

Правила:
- Worker обязан сохранять исходные sequence и correlation_id при повторной отправке того же пакета;
- correlation_id нельзя повторно использовать для другого содержимого;
- повтор последнего принятого telemetry sequence с другим correlation_id отклоняется как replay/out-of-order;
- после нового принятого sequence действует только receipt последнего кадра; старые повторы не превращаются в повторную доставку;
- ACK подтверждает admission в Host ingress queue, не обработку Point Runtime и не физический readback.

Это ограниченная in-memory идемпотентность одного последнего receipt на Worker session, а не durable exactly-once: после перезапуска Host/session состояние receipt не переживает рестарт. Для восстановления после Host crash потребуется durable receipt journal, согласованный с durable ingress/checkpoint.


## Защита ACK-loss retry от подмены payload

Идемпотентное подтверждение теперь привязано не только к Worker ID, generation, sequence и correlation_id, но и к SHA-256 fingerprint исходного payload:
- Host вычисляет SHA-256 по точным байтам telemetry payload;
- повтор с теми же correlation_id и SHA-256 получает ACK без повторного enqueue;
- тот же sequence/correlation_id с другим payload отклоняется как `CorrelationIdPayloadMismatch`;
- header-only проверка не может подтвердить повтор telemetry: для duplicate требуется предъявить исходные байты payload;
- fingerprint хранится только в памяти текущей Worker session и только для последнего telemetry frame.

Это устраняет возможность случайно или намеренно получить ACK для изменённого содержимого при повторном использовании correlation_id. Это не криптографическая аутентификация Worker (она обеспечивается OS peer identity), не durable receipt journal и не exactly-once после рестарта Host.


## C Worker Data Plane SDK — foundation implementation

Добавлен самостоятельный dependency-free C11 SDK в `native-workers/worker-data-plane-v1`:
- `include/avic_worker_data_v1.h`: публичные поля кадра, decoded view, статусы ошибок и API encode/decode;
- `src/avic_worker_data_v1.c`: явное big-endian кодирование/декодирование без отправки packed struct в wire, строгая проверка размера, kind, flags, Worker ID, generation, sequence и message shape;
- `tests/golden_vector.hex`: единый wire fixture, который читают и C tests, и Rust unit test;
- `tests/test_worker_data_v1.c`: encode/decode, fixture byte-for-byte, malformed frames, границы и максимальный payload 1 MiB;
- CMake targets с предупреждениями как ошибками и отдельным sanitizer режимом.

Старый include в Rust runtime оставлен как compatibility wrapper на авторитетный SDK header. Это только codec/framing SDK: он не открывает IPC transport, не аутентифицирует peer, не выдает generation и не реализует ACK retry/session semantics. Production Workers не подключать до отдельной реализации и acceptance транспорта.


## Первичная проверка C SDK — найденная ошибка тестового вектора

Первый самостоятельный CI прогон подтвердил успешную конфигурацию и сборку C SDK на Linux, но тест некорректно формировал negative case: он перезаписывал завершающий NUL в Worker ID, после чего получалась другая, но допустимая строка. Исправлен сам тест: теперь отдельно проверяются ненулевой байт после NUL-padding и недопустимый символ внутри ID. Это не дефект декодера; повторный CI должен подтвердить обе проверки на Linux, Windows и под ASan/UBSan.


## Проверка C SDK и общего wire fixture — CI #46483188792

На commit `c25ef270467a801589e15880efbfaed3acda52d4`:
- C codec build + tests: Linux PASS;
- C codec build + tests: Windows PASS;
- ASan + UBSan: PASS;
- общий golden vector читается C-тестом и Rust parser test.

Rust CI на том же commit #46483188702:
- Linux: 146 tests passed, Clippy PASS, formatting PASS;
- Windows: 130 tests passed, Clippy PASS, formatting PASS.

Это подтверждает framing/codec contract и byte-level совместимость тестового кадра. Это НЕ подтверждает транспорт, OS peer authentication, reconnect/session orchestration, production worker integration, field device interoperability или command safety.


## Linux UDS client — transport slice in progress

Добавлен Linux-only `avic_worker_uds_client` поверх C codec:
- клиент принимает только полностью сформированный `TELEMETRY_BATCH` кадр; сам не генерирует sequence, correlation_id или generation;
- до connect проверяет, что endpoint — Unix socket, владелец совпадает с ожидаемым UID, а mode не разрешает доступ группе/остальным;
- после connect сверяет kernel `SO_PEERCRED` по PID, UID и GID ожидаемого Rust Host;
- connect и полный обмен имеют отдельные bounded deadlines; чтение/запись поддерживают partial I/O и EINTR/EAGAIN;
- ответ ограничен ACK без payload либо NACK с двухбайтовым кодом; Worker ID, generation, sequence и correlation_id ответа обязаны совпасть с запросом;
- timeout не меняет и не уничтожает исходный кадр: вызывающий Worker обязан сохранить exact bytes и повторять их с теми же sequence/correlation/payload для idempotent receipt.

ACK здесь означает только admission в Host ingress lane. Клиент не интерпретирует его как device readback или выполнение команды.

**Ограничения текущего среза:** Linux only; Windows Named Pipe client/server Data Plane отсутствуют; не проведён end-to-end тест с настоящим Rust `WorkerUdsEndpoint`; нет автоматической retry/backoff политики и durable receipt; production C Worker не переключён. До всех перечисленных acceptance этот транспорт не допускается к production worker.


## Linux UDS client acceptance — CI #46484409751

На commit `3c5d29ad7080e9e3a107de7268591ef9f6c701ca`:
- Linux codec + UDS client: 2/2 CTest passed;
- Linux ASan/UBSan: PASS;
- Windows codec build + tests: PASS.

UDS mock-peer acceptance проверяет ACK, NACK и код отказа, response correlation mismatch, peer PID mismatch и I/O timeout. Peer identity проверяется через kernel SO_PEERCRED; socket file — по типу, owner UID и private mode.

Ограничение: это fork-based mock peer, не end-to-end с Rust `WorkerUdsEndpoint`. Реальную Rust↔C интеграцию, Windows Named Pipe transport, reconnect/retry policy, production C Worker migration и field acceptance ещё предстоит выполнить.


## C ↔ Rust end-to-end transport test — added, pending CI

Linux Rust unit test `c_uds_client_interoperates_with_rust_worker_endpoint_end_to_end` compiles the real C codec + UDS client + a small C Worker helper with the system C compiler, then connects that child process to the actual Rust `WorkerUdsEndpoint`.

The test binds the Rust endpoint to the C child PID/UID/GID, sends a valid telemetry batch, receives the real Rust ACK, checks correlation and queue admission, then publishes the decoded PointValue into StationRuntime and verifies the trusted source, generation, timestamps and quality.

This is the first actual C-client ↔ Rust-endpoint integration test. It is Linux-only because the current Data Plane transport is Linux UDS. The test is added but not yet accepted until the Linux Rust CI completes. Windows Named Pipe transport and production C Worker migration remain separate work.


## C ↔ Rust UDS end-to-end acceptance — PASS

На code commit `ac6529a44d4914c54bfed2177dbe2e307ef98b21` Linux Rust CI #46485409128 выполнил тест `c_uds_client_interoperates_with_rust_worker_endpoint_end_to_end` успешно:
- C helper скомпилирован из реального SDK codec и Linux UDS client;
- C процесс аутентифицирован Rust endpoint по фактическому PID/UID/GID;
- C отправил TELEMETRY_BATCH и получил ACK от настоящего Rust `WorkerUdsEndpoint`;
- пакет принят в зарегистрированную Worker lane;
- StationRuntime опубликовал PointValue с доверенным source_id, generation, receive/server timestamps и GOOD quality.

Это подтверждает Linux C↔Rust transport slice на loopback Unix Domain Socket. Это не подтверждает field-device interoperability, Windows transport, crash/reconnect recovery, durable receipt, command plane или production worker migration.


## Windows Named Pipe Data Plane — implementation and CI acceptance

Добавлен Windows telemetry transport slice:

**C client**
- local-only `\\.\pipe\avic-worker-{worker-id}` namespace; UNC/remote pipe paths are rejected;
- validates the connected server PID via `GetNamedPipeServerProcessId`;
- opens the Host process token and compares its `TokenUser` SID with the configured trusted Host SID;
- uses overlapped read/write with bounded I/O deadlines and handles partial transfers;
- validates ACK/NACK worker ID, generation, sequence and correlation ID against the original telemetry frame;
- ACK means Host ingress admission only.

**Rust Host endpoint**
- dedicated first-instance Named Pipe per Worker, byte-stream protocol v1;
- DACL grants access only to Host SID and the configured Worker SID; remote clients are rejected;
- accepts only the Supervisor-pinned PID and validates the impersonated client `TokenUser` SID;
- bounded overlapped connect/read/write; payload maximum and frame contract are checked before enqueue;
- telemetry is admitted to the same per-Worker bounded ingress lane and uses the same sequence/correlation/SHA-256 duplicate-retry rules as Linux UDS;
- `WorkerNamedPipeEndpointManager` binds only READY Worker PID + generation, rebinds on process/generation change, and removes endpoints when Worker leaves READY;
- Windows Supervisor wrappers reconcile endpoints during watchdog and synchronously deactivate them before stop/restart/stop-all.

**Acceptance already run**
- Rust Supervisor CI on commit `e698f484eca6d7679451ec95bb128e452cf8a36a`: Windows 132 tests PASS; Linux tests, rustfmt and Clippy PASS on both platforms. The two additional Windows tests cover READY gating, unchanged binding, generation rebind and unbind, plus pipe-name registration validation.
- Worker Data Plane SDK CI on commit `d835cc5f6fb80c4fa77b8371014971b7b33e8cbd`: Windows and Linux CTest PASS; Linux ASan/UBSan PASS. Windows now runs the actual C Named Pipe client against a local mock pipe server for ACK and NACK delivery.

**Not yet accepted / not implemented**
- Windows C client ↔ Rust `WorkerNamedPipeEndpoint` end-to-end acceptance now PASS: Rust CI builds the C helper with MSVC/CMake, starts it as a separate child process, binds the pipe to its real PID and TokenUser SID, receives telemetry, sends ACK, and verifies Point publication in StationRuntime.
- Dedicated deployed Worker service-account/SID provisioning and Windows process DACL acceptance (including Host process token query rights under the final service accounts) remain pending.
- No durable ACK receipt across Host restart, automatic reconnect/backoff policy, or real field-device acceptance.
- BACnet C Worker command/control requests still use legacy stdio Host Control; only telemetry and BACnet Server/COV application RPCs use the authenticated Worker Data Plane. This is a partial migration, not closure of the command path. Modbus TCP/RTU and all non-BACnet drivers are Rust-owned; no production Modbus C Worker belongs in the target architecture. The remaining BACnet gate is to migrate command/control without creating a second owner, then prove durable ACK receipts, reconnect/backoff and field-device acceptance.


### Windows C ↔ Rust end-to-end acceptance — PASS

Rust Supervisor CI `46491906001`, commit `d3d3c534642ebb4bdcb5a18fcd06462224333b23`:
- Windows: 133 tests PASS, including `c_named_pipe_client_interoperates_with_rust_endpoint_end_to_end`;
- Linux: 147 tests PASS;
- rustfmt and Clippy PASS on both platforms.

The Windows E2E test compiles a real C helper through the CMake SDK target, starts it as a separate child process, passes the local Named Pipe name, Host PID and Host SID, and binds the Rust endpoint to the child's actual PID and Worker SID. The C process sends a TELEMETRY_BATCH through the C SDK client, validates the ACK correlation fields, and exits successfully. Rust verifies the authenticated peer PID, queue admission, trusted source identity, generation, timestamps and quality, then publishes the PointValue into StationRuntime.

Worker Data Plane SDK CI `46491905883` also passes Windows and Linux CTest plus Linux ASan/UBSan.


## Bounded C telemetry retry policy

Added common transport retry API for Linux UDS and Windows Named Pipe:
- reuses the exact immutable frame bytes on every attempt; sequence, correlation ID and payload are never regenerated or mutated;
- bounded maximum attempts (1–16), total deadline (up to 60 seconds), exponential backoff, capped delay and deterministic per-frame jitter;
- per-attempt connect and I/O timeouts are reduced to fit the remaining total deadline;
- retries only transient CONNECT_TIMEOUT / CONNECT_ERROR / IO_TIMEOUT / IO_ERROR and NACK code 1 (ingress backpressure);
- peer identity mismatch, invalid frame/response, correlation mismatch and all other NACK codes fail closed without retry;
- retry wrapper is transport-neutral; platform adapters call the existing single-attempt UDS or Named Pipe client.

The exact-frame retry is safe with the Host session receipt: a repeated accepted frame with identical Worker ID, generation, sequence, correlation ID and SHA-256 payload fingerprint receives a duplicate ACK without a second ingress enqueue. The receipt remains in-memory and covers only the last telemetry receipt; this is not durable exactly-once across Host restart.

**C tests:** Linux and Windows include a dedicated retry-policy test covering transient retry, backpressure NACK retry, non-retryable NACK, peer identity failure, max-attempt limit and byte-for-byte frame preservation.


## 17. DEV356 — нормативная политика IPC, backpressure и подтверждения событий

Этот раздел уточняет существующий Worker Data Plane v1. Он не заменяет wire contract и не объявляет production readiness.

### 17.1. Зафиксированный IPC выбор

Высокочастотный C Worker ↔ Rust Station Runtime остаётся локальным бинарным, versioned, authenticated и bounded Data Plane:

- Linux: Unix Domain Socket (UDS) с kernel peer credentials;
- Windows: local Named Pipe с проверкой PID, TokenUser SID и DACL;
- отдельный endpoint/session и отдельная bounded ingress lane на каждый Worker;
- Rust Station Runtime владеет ingress admission, очередями, sequence/generation acceptance, публикацией и durable WAL;
- Rust Supervisor владеет lifecycle и OS process identity, но не переносит telemetry payload;
- Host Control IPC и Supervisor Control IPC не используются для telemetry;
- gRPC/JSON/text serialization запрещены на high-frequency hot path;
- shared-memory ring buffer не выбирается текущим production transport: он может быть рассмотрен только отдельным ADR после доказательства memory ownership, atomics/memory ordering, ACL, crash recovery, backpressure и parity Windows/Linux. C ABI/packed structs не являются wire schema.

Таким образом, текущая реализация UDS + Named Pipe остаётся выбранным путём. Это не утверждение о завершённой production интеграции: C↔Rust transport slices существуют, но field worker migration, full reconnect/session orchestration и final service identity acceptance остаются отдельными gates.

### 17.2. Разные классы данных — разные гарантии

**A. Периодическая телеметрия / latest-value samples**
- C protocol loop никогда не ждёт свободного IPC, WAL, fsync или обработки Point Runtime.
- Передача выполняется через bounded non-blocking attempt с ограниченным временем на transport adapter; повтор/backoff выполняется вне протокольного timing loop.
- Если Rust ingress lane переполнена, Runtime возвращает явный backpressure NACK; C сохраняет exact immutable frame в bounded RAM retry slot/queue и повторяет в пределах deadline.
- При исчерпании RAM/deadline допускается потеря промежуточных periodic samples согласно per-point policy (coalesce/latest-value или drop oldest); каждый пропуск отражается sequence gap/drop counter и quality/diagnostic. Тихое удаление с GOOD quality запрещено.
- ACK текущего TELEMETRY_BATCH означает только атомарный admission в bounded Rust ingress lane. Он не означает WAL commit.

**B. Критичные события / alarm / confirmed event notifications / CoV**
- События не смешиваются с periodic telemetry lane и не вытесняются обычными samples.
- Для каждого Worker существует отдельный bounded event quota (items + bytes) и отдельные счётчики overflow/reject; station-wide event budget также обязателен.
- C Worker может удерживать неподтверждённое событие только в ограниченной volatile RAM очереди. Disk WAL/spool в C запрещён.
- Для AVIC event delivery вводится отдельная семантика receipt: VOLATILE_ACCEPTED (только RAM ingress) и DURABLE_COMMITTED (Rust Runtime подтвердил commit в WAL). Обычный telemetry ACK нельзя трактовать как DURABLE_COMMITTED.
- DURABLE_COMMITTED выдаётся только после WAL commit, с идентификатором события/источника и idempotency key; повтор события до durable receipt должен быть идемпотентным и не создавать вторую alarm/event запись.
- Протокольный ACK источнику (например, подтверждённое BACnet событие) отправляется только согласно protocol-specific timing/receipt profile. Если протокол требует ACK раньше, чем возможен durable WAL commit, этот ACK может означать только VOLATILE_ACCEPTED; такая потеря при аварии до WAL должна быть явно отражена в reliability profile и не может называться гарантированной durable delivery.
- Если volatile event quota исчерпана, Worker не блокируется и не молча выбрасывает событие: фиксирует overflow/loss diagnostic, применяет только заранее определённую протокольную реакцию (например, не подтверждать/отрицать при поддержке протокола, иначе принять физическое ограничение и сигнализировать loss). Нельзя обещать отсутствие потерь, если источник не поддерживает replay/retention.

### 17.3. ACK/receipt levels — не смешивать

| Receipt | Значение | Что НЕ гарантирует |
|---|---|---|
| TRANSPORT_ACK | Кадр аутентифицирован и принят в bounded Rust ingress lane | WAL commit, обработку Point Runtime, alarm persistence |
| VOLATILE_ACCEPTED | Критичное событие принято в volatile event ingress | Сохранность после падения Host/питания |
| DURABLE_COMMITTED | Rust Runtime подтвердил WAL commit события | Доставку команды или физический readback |
| COMMAND_ACK | Command Engine принял/обработал командный запрос согласно OWN contract | Физическое исполнение устройства |
| PHYSICAL_READBACK | Независимое подтверждение физического состояния | Не выводится из transport/event ACK |

Текущий wire-level ACK/NACK v1 остаётся TRANSPORT_ACK/NACK. Event receipt levels требуют отдельного versioned message kind/schema и не должны имитироваться переиспользованием telemetry ACK.

### 17.4. Timing и backpressure — обязательные условия

- Ни write/fsync, ни ожидание очереди Runtime, ни повторная передача не выполняются в MS/TP token/service loop.
- Protocol receive loop выполняет bounded enqueue/notify и возвращается к обработке протокольных таймеров; все потенциально блокирующие операции находятся в отдельном transport worker/task с ограниченными очередями.
- Queue-full является штатным результатом admission, а не причиной блокировки C Worker.
- Все очереди ограничены одновременно по item count и bytes; обязательны per-Worker и Station-wide budgets, deadlines, high-water marks, overflow counters и наблюдаемость gaps.
- Fairness не позволяет одному flood Worker вытеснить другие Workers или Station Runtime/FBD.
- При остановке Runtime/потере канала Worker переходит в bounded disconnected state; после исчерпания буфера применяет class-specific loss policy и сообщает о потерях после восстановления.
- Ни drop-oldest, ни drop-newest не являются глобальной политикой: periodic telemetry использует per-point coalesce/latest-value или drop policy; critical events имеют отдельную очередь и не вытесняются telemetry.

### 17.5. Admission gates перед production

Обязательные тесты:
1. saturation per-Worker и Station-wide item/byte budgets;
2. доказательство, что protocol loop не блокируется при slow reader, queue full, disconnect и retry;
3. telemetry gap/quality/drop counters и отсутствие silent GOOD loss;
4. critical event isolation от telemetry flood;
5. event queue saturation и точная protocol-specific реакция;
6. потеря ACK до/после enqueue и до/после WAL commit;
7. crash/restart Runtime и Worker, replay/idempotency и duplicate suppression;
8. VOLATILE_ACCEPTED не подменяет DURABLE_COMMITTED;
9. Windows Named Pipe и Linux UDS parity, process identity/ACL и reconnect;
10. MS/TP timing/jitter под CPU, IPC, WAL и telemetry flood load на реальном RS-485 hardware.

До прохождения этих проверок нельзя заявлять end-to-end durable event delivery или отсутствие потерь. Текущие C↔Rust E2E transport tests доказывают telemetry admission/ACK path, но не durable event path.
