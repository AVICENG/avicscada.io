# MQTT C Worker — технический аудит и план доведения до admission gate (DEV001)

Дата аудита: 2026-12-03  
Базовый commit: `942bcde30ae4acc0618c22cb19b1163d88442da6`  
Ветка работы: `work/mqtt-c-worker-dev001`

## 1. Текущая исходная точка

В репозитории уже существует `native-workers/mqtt-c-worker`:

- `src/main.c` — C11 executable на Eclipse Paho MQTT C Async API;
- `CMakeLists.txt` — сборка Paho MQTT C v1.3.16, Jansson v2.14.1 и OpenSSL;
- Worker реализует framed `avic.driver.ipc` v1, scope/generation проверки, Supervisor READY handshake, heartbeat ACK, bounded callback-to-stdout event queue, MQTT 3.1.1 subscribe, QoS 0..2, TLS CA trust, automatic reconnect, STOP и shutdown;
- конфигурация намеренно запрещает secret-поля: username/password/client credentials пока не передаются из SecretStore;
- MQTT publish/write намеренно возвращает `WRITE_DISABLED`.

В отдельном `mqtt-paho-c-probe` имеется минимальный Paho create/callback/destroy self-test. Это проверка API библиотеки, не acceptance MQTT Worker.

## 2. Подтверждённые разрывы

На базовом commit аудит дерева и исходников выявил:

1. Для `mqtt-c-worker` отсутствуют собственные unit/CTest tests и отдельный Linux/Windows CI workflow.
2. MQTT callback публикует событие `sample` в stdout IPC writer queue. Он **не** использует общий `worker-data-plane-v1` C SDK и не доставляет значения в Rust Station Runtime.
3. Текущий `on_message` принимает только текстовый payload без NUL и проверяет его через Jansson string construction; типизированная JSON-семантика MQTT payload ещё не определена. Нельзя считать произвольную строку достоверным PointValue.
4. `configure()` проверяет ограниченный набор полей, но не проверяет дубли `point_id/topic`, wildcard/filter semantics, UTF-8/control chars для topic и точную схему MQTT binding.
5. MQTT client создаётся с `cleansession=1`; durable subscription/session и MQTT 5 semantics не реализованы. На этом этапе заявляется только MQTT 3.1.1.
6. Reconnect повторно вызывает subscribe, но нет тестов на reconnect storm, duplicate delivery, retained message, broker restart, subscription failure и bounded callback queue overflow.
7. TLS использует CA file и TLS 1.2+, но не доказаны hostname/SAN verification и отказ при недоверенном сертификате на Linux и Windows. Нельзя заявлять production TLS acceptance без тестов.
8. Нет SecretStore handoff. Запрещено добавлять пароль/токен в IPC configure JSON или логи; аутентификация broker credentials остаётся disabled до отдельного безопасного механизма.
9. Нет проверки graceful STOP под нагрузкой: callback concurrency, unsubscribe/disconnect deadline, writer drain и гарантированное завершение Paho callbacks.
10. Нет полноценного MQTT → canonical typed telemetry → authenticated OS Data Plane → Rust WorkerIngress → StationRuntime acceptance.
11. Нет worker artifact manifest/release provenance/Registry integration evidence для MQTT artifact.

## 3. Архитектурные ограничения (обязательны)

- MQTT protocol client и parsing — C Worker; не Python runtime и не Rust protocol stack.
- Rust Supervisor — единственный владелец процесса, watchdog, timeout, restart, STOP/EOF/reap и generation fencing.
- Python AVIC Core только формирует/компилирует конфигурацию и deployment artifacts.
- Control plane `avic.driver.ipc` не является telemetry hot path.
- MQTT samples идут только через общий `worker-data-plane-v1` C SDK в отдельную authenticated per-Worker lane Rust Station Runtime.
- Data Plane ACK означает только ingress admission, не выполнение команды и не физический readback.
- MQTT v1 — read-only subscription Worker. Любой publish/write запрещён до отдельного Command Engine/OWN контракта; не добавлять прямой MQTT command bypass.
- Point binding выдаётся только доверенной конфигурацией Host после Runtime staged-start session activation. Worker не назначает себе station/runtime generation.
- На Windows обязателен Named Pipe с проверкой ожидаемой OS identity; на Linux — UDS с kernel peer credentials. Нельзя считать один transport доказательством для другой платформы.
- Fail closed: неизвестная схема, topic, тип, generation, identity, QoS, TLS trust или transport admission не создают GOOD PointValue.

## 4. Целевой контракт MQTT Worker v1

### Протокол

- MQTT 3.1.1 на первом acceptance slice; MQTT 5 — отдельная версия после согласования.
- Только TLS endpoint `ssl://`; TLS 1.2 минимум, проверка цепочки и hostname обязательны.
- QoS 0/1/2 на входящих подписках с явным сохранением фактического QoS и duplicate/retain flags в диагностике.
- Bounded payload, topic length, subscription count, in-flight messages, callback queue items/bytes и rate budget.
- Reconnect с bounded exponential backoff/jitter; повторная подписка идемпотентна; сообщения старой runtime session fenced.
- Конфигурация без broker secrets до готового SecretStore handoff. Запрещены секреты в argv, env, stdout/stderr и обычном IPC JSON.

### Point binding и типизация

- Binding задаёт точный topic filter, point_id, QoS и утверждённый decoder profile.
- Decoder profile определяет допустимый payload format (строгий JSON object/primitive либо отдельный явно выбранный text/number/boolean decoder), диапазон, единицы и timestamp semantics.
- Невалидный payload, неразрешённый topic или неоднозначный decoder не создают GOOD sample.
- MQTT protocol timestamp (если он явно присутствует в утверждённом payload profile) отделяется от локального receive timestamp; локальное время приёма не выдаётся за source timestamp.
- Retained message и duplicate QoS delivery отражаются в flags/quality policy; повтор не должен маскироваться как новое физическое измерение.

### Data Plane

- Повторно использовать `worker-data-plane-v1` SDK без fork/private frame format.
- Дескриптор endpoint/session/runtime_generation/epoch/process identity приходит в финальном Configure после Rust staged-start ActivateBinding.
- Publisher строит canonical typed telemetry batch, сохраняет sequence/generation, отправляет неизменяемый frame с bounded retry и ожидает ACK/NACK.
- Нет fallback на stdout IPC для samples и нет прямой записи в PointStore.

## 5. План реализации по этапам

### DEV001 — аудит и branch isolation
- Зафиксировать baseline, найденные gaps, архитектурные запреты и критерии приёмки.
- Работать в отдельной ветке, не менять PR #145 и не задерживать BACnet/IP / Modbus TCP.

### DEV002 — testable core и конфигурационный gate
- Разделить конфигурацию/validation, topic binding table, payload decoder и Paho lifecycle на тестируемые C модули.
- Строгая схема и exact-key validation; дубли point/topic/filter reject; лимиты; malformed UTF-8 и NUL; wildcard policy.
- CTest unit suite на Linux и Windows, sanitizer suite на Linux.

### DEV003 — TLS / broker lifecycle
- Локальный broker integration suite с CA/server cert fixtures для valid CA, unknown CA, expired cert, hostname mismatch, broker unavailable/restart.
- Доказать connect timeout, bounded reconnect, resubscribe, STOP during connect/reconnect and callbacks, no callback-after-destroy.
- Не включать username/password пока SecretStore handoff не реализован.

### DEV004 — typed payload and Data Plane publisher
- Встроить общий C SDK и transport adapters; не создавать отдельный transport.
- Строго типизировать payload по configured decoder profile.
- Runtime descriptor injection только после staged Start binding activation.
- Linux UDS и Windows Named Pipe tests с peer identity, stale generation, ACK/NACK, timeout/retry и queue pressure.

### DEV005 — Rust Supervisor integration
- Trusted Registry artifact + driver_id `mqtt`, process lifecycle только через Rust Supervisor.
- READY, heartbeat, configure, start, STOP ACK/EOF/reap, restart fencing и quarantine.
- Никакого Python subprocess launcher или прямого запуска из Python.

### DEV006 — admission and release
- Per-Worker resource isolation, fairness/fault isolation, quality mapping, observability, CI evidence.
- Windows + Linux build/CTest/smoke; Linux ASan/UBSan; broker integration; Rust StationRuntime E2E; manifest provenance.
- MQTT readiness повышается только по фактическим результатам всех критериев. До этого статус NOT ACCEPTED.

## 6. Приёмочная матрица

| Область | Минимальное доказательство |
|---|---|
| C build | Linux + Windows C11 build, warnings-as-errors |
| Unit tests | config/topic/payload/queue/lifecycle tests |
| TLS | valid CA success; unknown CA, expired cert, hostname mismatch fail |
| MQTT lifecycle | connect/reconnect/resubscribe, broker restart, bounded shutdown |
| QoS | 0/1/2, duplicate delivery, retained flag, out-of-order/duplicate semantics |
| Resource limits | max topic/payload/subscriptions/in-flight/queue/rate; overflow fail closed |
| IPC | exact contract, sequence, scope, generation, malformed frame rejection |
| Data Plane | authenticated UDS + Named Pipe, process identity, runtime generation, ACK/NACK |
| Runtime | real Worker → Rust StationRuntime → canonical PointValue, per-Worker lane |
| Fault isolation | broker outage/flood/worker crash не блокирует соседний Worker |
| Security | no secrets in argv/env/logs/IPC; TLS trust enforced |
| Lifecycle | Rust-only start/stop/restart, STOP ACK + EOF + OS reap, quarantine |
| Release | signed immutable artifact manifest, platform provenance, test evidence |

## 7. Статус на момент DEV001

- EXISTING SOURCE: MQTT C Worker skeleton and Paho async integration.
- IMPLEMENTED IN SOURCE (not CI-accepted): IPC v1 framing/handshake, basic MQTT 3.1.1 TLS connect/subscribe, QoS 0..2 config, reconnect callbacks, bounded event queue, read-only command policy.
- NOT IMPLEMENTED: CTest suite, MQTT CI, typed decoder profiles, Data Plane publisher, Rust Runtime E2E, broker auth SecretStore handoff, production TLS evidence, release admission.
- TESTED: no new tests executed in this DEV001 audit.
- ACCEPTED: NO. MQTT Worker is not production-admitted.

Никакая readiness/процентная оценка не повышается этим аудитом.
