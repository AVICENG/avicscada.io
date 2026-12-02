# AVIC Worker Data Plane v1.0 — framing contract

Статус DEV352: **C/Rust framing, бинарный AVTP payload codec, Linux UDS и Windows Named Pipe transport slices, OS peer checks, endpoint lifecycle, ACK/NACK и bounded retry реализованы; authenticated session binding и публикация в StationRuntime намеренно fail-closed и ещё не завершены. Ни один драйвер не допущен к production.** Frame protocol major/minor 1.0; payload schema AVTP v1. Область: C Native Worker ↔ Rust Station Runtime. Не относится к Rust Supervisor Host Control IPC и Station-to-Station Protocol.

Исторические заметки ниже сохраняют последовательность реализации. Если старый раздел говорит, что функция отсутствует, а DEV352 current status ниже подтверждает её реализацию, приоритет имеет DEV352.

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

- authenticated Worker session: session_id, epoch, key_id и HMAC-SHA256 verification/generation на каждой Data Plane frame;
- безопасная выдача per-Worker session key через OS-protected one-time handoff (Linux sealed memfd/inherited FD; Windows restricted inherited handle или ACL-protected one-time pipe);
- binding authenticated session context к WorkerUdsEndpoint / WorkerNamedPipeEndpoint и WorkerIngressHub::enqueue_bound_batch;
- прямой admission в StationRuntime после проверки session_id/epoch/key_id/MAC; сейчас unbound enqueue намеренно заканчивается SessionNotAdmitted quarantine при публикации;
- единая trusted session registry между Rust Supervisor, Host Control/session handshake и Rust Station Runtime;
- интеграция production BACnet/Modbus/MQTT/SNMP/OPC UA/KNX C Workers с бинарным Data Plane SDK; их текущие JSON/stdout/Python adapter пути — legacy transition, не production path;
- durable ACK receipt/checkpoint across Host restart, automatic reconnect/session re-establishment и field-device soak;
- command channel, OWN, leases, fencing, physical ACK/readback;
- production evidence collection и точный acceptance каждого Worker profile.

Не подключать production C Workers к StationRuntime, пока не реализованы authenticated session, protected key handoff, bound ingress и Linux/Windows acceptance. OS PID/UID/SID checks сами по себе не заменяют обязательную session authentication.

## 8. Обязательная изоляция каналов и проверка каждого драйвера

Общее PointValue schema и общий IPC/Data Plane envelope — это общий контракт, а не одна общая очередь или один общий исполнительный канал для всех драйверов. По более позднему нормативному ADR C Workers Only от 01.12.2026 все протокольные драйверы, включая KNX, должны быть C Workers. Ранее упомянутое исключение KNX Python Adapter Host superseded и не допускается в production. Python DriverManager не владеет процессами и не является telemetry hot path.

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

Ни один протокольный драйвер (BACnet/IP, Modbus TCP/RTU, MQTT, SNMP, OPC UA, Siemens S7 и любой будущий C-протокол) не допускается к production enablement, пока для его конкретного C Worker не пройдены все проверки. KNX/xknx — единственное исключение по языку: отдельный Python Adapter Host profile под lifecycle Rust Supervisor; не часть C SDK и не Native C Worker Host. Для него действует отдельная Python runner acceptance matrix с эквивалентными quality/fault-isolation требованиями:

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
## 12. Binary AVTP telemetry payload codec and canonical quality mapping

DEV352 заменяет JSON payload на строгий бинарный AVTP v1 codec. JSON/text serialization запрещены на Worker Data Plane hot path.

Payload layout (все integer — unsigned big-endian):

| Offset | Size | Поле |
|---:|---:|---|
| 0 | 4 | magic = AVTP (0x41565450) |
| 4 | 2 | schema_version = 1 |
| 6 | 2 | item_count (1..4096) |

Каждый item содержит фиксированный 30-byte header, затем point_id и value bytes:
- point_id_len u16;
- value_type u8;
- quality u8;
- reserved u16 (обязан быть 0);
- point_sequence u64 (обязан быть ненулевым);
- source_timestamp_ns u64 (0 означает отсутствие source timestamp);
- status_flags u32;
- value_length u32;
- point_id UTF-8/ASCII identifier bytes;
- value bytes.

Value types: NULL=0 (0 bytes), BOOL=1 (1 byte 0/1), I64=2 (8 bytes two's complement), U64=3 (8 bytes), F64=4 (8-byte IEEE-754, finite only), UTF8=5 (0..4096 bytes, valid UTF-8, no embedded NUL). Point ID ограничен 256 ASCII bytes из [A-Za-z0-9._:-]. Duplicate point IDs within one batch reject the entire batch. Trailing bytes, unknown types, bad lengths, invalid quality and non-finite floats fail closed.

Quality mapping: GOOD → Good, UNCERTAIN → Uncertain, BAD → Bad, COMM_LOST → CommLost. Неизвестная quality отклоняется. source_id, generation, receive_timestamp_ns и server_timestamp_ns инжектируются доверенным ingress; Worker не может передать или подменить эти поля.

Implementation:
- C SDK: include/avic_worker_payload_v1.h, src/avic_worker_payload_v1.c;
- Rust decoder: rust/avic-system-runtime/src/worker_payload.rs;
- shared C/Rust fixture: native-workers/worker-data-plane-v1/tests/golden_vector.hex;
- C conformance tests cover all scalar types, UTF-8, malformed values, size limits and fail-before-write behaviour.

Payload codec is implemented and tested as a codec boundary; it does not itself authenticate a Worker or authorize StationRuntime publication.

## 13. OS transport → binary codec → bounded Worker lane

Linux UDS and Windows Named Pipe endpoints authenticate local process identity (Linux SO_PEERCRED PID/UID/GID; Windows pipe ACL, PID and TokenUser SID), validate the fixed frame, decode AVTP binary payload and atomically enqueue the complete batch into an isolated bounded Worker lane.

Critical admission boundary: current endpoint implementations call the legacy unbound WorkerIngressHub::enqueue_batch. The queue accepts the decoded batch, but publish_next() rejects it with PointPublishError::SessionNotAdmitted; StationRuntime point state remains unchanged. This is intentional fail-closed behaviour until trusted session_id/epoch/key_id and HMAC context are bound to the endpoint and enqueue_bound_batch is used. ACK currently confirms only local lane admission, not StationRuntime publication.

C/Rust UDS and Windows Named Pipe E2E clients now send binary AVTP payloads, not JSON. The tests assert successful OS peer authentication, frame/payload decode, ACK/correlation and bounded queue admission, followed by explicit quarantine at the unbound session boundary.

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
- Production BACnet/Modbus C Workers have not migrated; legacy stdio Host Control remains the active path. Never run both owners for the same Worker.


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


## DEV352 — current implementation truth and mandatory next gate

Implemented on the DEV352 branch:
- C11 AVWK frame codec and AVTP binary telemetry encoder;
- Rust AVWK frame validator and AVTP strict decoder;
- shared binary golden vector used by C and Rust;
- Linux UDS client/server and Windows Named Pipe client/server with OS peer identity checks;
- per-Worker bounded ingress lanes, generation/sequence guard, endpoint lifecycle tied to Rust WorkerSupervisor, ACK/NACK and bounded exact-frame retry;
- C↔Rust UDS and C↔Rust Named Pipe tests updated to binary payload format.

Still blocked:
1. Worker Data Plane frames do not yet carry authenticated session_id/epoch/key_id/HMAC context.
2. Rust endpoints do not yet receive a verified Worker session object from Host Control/session handshake.
3. Endpoints still enqueue as unbound; StationRuntime publication returns SessionNotAdmitted. No point value is published.
4. OS-protected one-time key handoff from Supervisor to C Worker is not implemented.
5. Protocol C Workers have not migrated from their legacy JSON/stdout adapters to the binary SDK.

**Production status: NOT ACCEPTED for every driver.** Passing frame/codec/transport tests is necessary but insufficient. Next implementation gate is authenticated Worker session + protected key handoff + enqueue_bound_batch + StationRuntime publish on Linux and Windows, followed by migration of each protocol C Worker and per-driver acceptance.
