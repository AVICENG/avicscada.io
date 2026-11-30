# AVIC Worker Data Plane v1.0 — framing contract

Статус: **реализован framing/validation foundation; transport и payload codec не реализованы**. Версия major 1, minor 0. Область: C Native Worker ↔ Rust Station Runtime. Не относится к Rust Supervisor Host Control IPC и Station-to-Station Protocol.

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
| 4 HEARTBEAT | Worker → Runtime | Живость канала; generation и sequence обязательны |
| 5 ACK | Runtime → Worker | Подтверждение конкретного correlation_id |
| 6 NACK | Runtime → Worker | Отказ конкретного запроса/кадра с correlation_id |

ACK означает только подтверждение конкретной стадии протокола, которую определит payload/status contract. Он не означает, что физическое устройство выполнило команду, что точка прочитана обратно или что процессное состояние достигнуто. Команды и ACK/Readback для физического управления будут определены отдельно через Command Engine / OWN.

## 4. Generation, sequence, identity

- Worker ID должен совпасть с доверенной записью Registry и ожидаемым station binding; строка в frame не создаёт доверие.
- Все сообщения, кроме начального HELLO, должны иметь ненулевой station_generation.
- Generation должен совпасть с активным разрешённым поколением Worker/Station; старое поколение отвергается.
- TELEMETRY_BATCH и HEARTBEAT имеют ненулевой sequence. Приёмная сторона должна проверять монотонность sequence в пределах канала/generation и отдельно учитывать gaps/duplicates.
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

- transport endpoint (Unix domain socket / Windows named pipe) and OS identity binding;
- C SDK encode/decode helpers and compile-time cross-language golden-vector test;
- typed telemetry payload schema/codec and mapping into PointValue;
- runtime-issued session generation and registry capability binding;
- per-channel sequence/gap/duplicate state and replay protection;
- end-to-end backpressure, fairness, quarantine/dead-letter and bounded concurrent frame buffers;
- ACK/NACK payload/status semantics and delivery durability;
- command channel, OWN, leases, fencing, physical ACK/readback;
- integration tests with real C Worker, crash/reconnect and hostile frames.

Не подключать production C Workers к этому framing foundation, пока не реализованы payload codec, OS-authenticated transport, generation/session binding и acceptance tests.
