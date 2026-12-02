# MQTT Paho C Worker — DEV267

## Назначение

Отдельный C-процесс на Eclipse Paho MQTT C 1.3.16. Целевая архитектура: Rust Supervisor единолично владеет OS lifecycle Worker; Rust Station Runtime владеет Point/Signal Runtime, WAL и admission; C Worker выполняет только MQTT protocol I/O и bounded volatile buffering. Python AVIC Core остаётся Engineering/Configuration/Deployment plane. Текущий DEV267 Driver SDK v1 IPC adapter — временный LEGACY integration path, не production process ownership и не production Data Plane.

## Реализовано в DEV267

- Paho MQTT Async C client, отдельный executable.
- AVIC IPC handshake, scope identity, generation fencing, входная sequence validation и correlated responses.
- MQTT 3.1.1 TLS 1.2+ connect with trusted CA and hostname verification, подписки по настроенным topic filters, QoS 0/1/2.
- Automatic reconnect и повторные подписки после успешного соединения.
- Callback копирует topic/payload в JSON event и освобождает память Paho.
- Callback не пишет в IPC stdout: события идут через bounded queue (256 событий, 8 MiB) и отдельный writer thread.
- Максимальный MQTT payload 256 KiB; начальный профиль принимает только UTF-8 text.
- Один сериализованный IPC stdout writer для ответов и событий; общий monotonic sequence.
- Ответы получают собственный UTC `sent_at`, а не копируют время запроса.
- Состояние подключения синхронизируется отдельной блокировкой между Paho callbacks и IPC-потоком.
- Ошибки выделения памяти, сериализации и отправки критических IPC-событий приводят к fail-closed завершению процесса; протокольные ошибки main loop возвращают ненулевой exit code.
- MQTT publish/write команды отвергаются.
- Linux Mosquitto round-trip test target: C Worker → IPC → MqttCWorkerPointAdapter → Point Runtime.
- Windows build target переведён на MSVC; worker использует Windows-native critical sections/condition variables/thread, Linux — pthread.

## Ограничения

- MQTT 5.0 пока не включён в C Worker; Driver Manager явно отклоняет MQTT 5.0 для C engine, а Python fallback остаётся доступен.
- TLS и credential broker handoff не реализованы. tls_ca_file с C engine отклоняется. Пароли, токены и ключи не принимаются в worker config.
- Anonymous TCP only; TLS/username/password не поддерживаются.
- Бинарные MQTT payloads не публикуются в Point Runtime; требуется UTF-8 текст.
- Discovery и MQTT publish/control отсутствуют.
- Добавлены native negative-config checks (MQTT 5.0, TLS, QoS/port range) и Mosquitto broker restart → automatic reconnect → resubscribe → Point Runtime sample acceptance для Linux/Windows CI.
- Queue overflow fault injection, TLS, long broker soak и hardware broker acceptance остаются незакрыты.
- Завершение Paho disconnect lifecycle под интенсивным трафиком требует отдельного soak/fault-injection подтверждения.
- Наличие сборки не означает готовность драйвера; MQTT остаётся 🟧 до завершения CI и дополнительных негативных тестов.

## Дополнение по DEV267f CI

- Linux CMake configure/build прошёл; Mosquitto-to-Point-Runtime integration: **2 passed**.
- Windows MSVC configure прошёл, но компиляция Worker остановилась: `jansson.h` не найден в include path цели. В CMake добавлены публичный generated include и source include каталоги Jansson.
- Отключена ненужная сборка upstream Jansson test suite в составе Worker build.
- Новый CI на DEV268c должен подтвердить Windows build и свежие IPC lifecycle/timestamp checks.

## DEV268d — расширение Windows acceptance

Windows CI теперь устанавливает закреплённый Mosquitto 2.1.4 из официального Windows installer с SHA-256 verification, запускает изолированный localhost broker и выполняет полный `tests/test_mqtt_c_worker_dev267.py`, включая MQTT publish → native C Worker → IPC → Point Runtime. Это закрывает разрыв, при котором Windows ранее проверял только handshake.

## CI gates

Linux и Windows jobs собирают C Worker с OpenSSL и выполняют локальную TLS 1.2 Mosquitto acceptance: trusted CA, server identity verification, reconnect/resubscribe и telemetry round-trip. Отдельный negative test проверяет fail-closed hostname/IP mismatch. Эти проверки не заменяют mTLS/SecretStore, authenticated Supervisor ownership, direct Station Runtime Data Plane и WAL Outbox acceptance.


## DEV268p — CI broker lifecycle correction

The DEV268o CI attempt exposed that a background Mosquitto process cannot be started in one workflow step and relied upon in a later step: GitHub-hosted runner cleanup terminates orphan processes between steps. Windows readiness passed, but the following TCP preflight failed with connection refused. Linux also could not open a broker config stored under the workspace path.

The workflow now keeps broker startup, readiness checks, native Worker tests, log collection and broker shutdown in one step on both operating systems. Linux broker config is moved to `/etc/mosquitto/avic-ci.conf` with readable permissions. This is a CI harness correction, not a promotion of MQTT driver status. Reconnect, subscription rejection and soak/fault-injection gates remain open.

## Архитектурная фиксация C-only / DEV352+

MQTT остаётся отдельным C Worker на Eclipse Paho MQTTAsync. DEV267 не является завершённым промышленным Edge-to-Cloud Worker: сейчас код использует MQTT 3.1.1 over TLS 1.2 with CA-chain and hostname verification, `MQTTCLIENT_PERSISTENCE_NONE`, без mTLS/SecretStore, MQTT 5.0, Sparkplug B и durable offline spool. Plain TCP не поддерживается. Python adapter/launcher integration не соответствует целевой границе Rust Supervisor + direct Station Runtime Data Plane и является временным prototype path.

### Обязательные production gates

1. TLS 1.2+, CA-chain + hostname validation, mTLS profile, secure SecretStore credential/certificate handoff and rotation. Raw secrets must never enter JSON IPC/argv/env/logs.
2. MQTT 3.1.1 + 5.0 compatibility; persistent session and explicit session expiry; stable client ID; retained/LWT behavior.
3. QoS 0/1/2 tests with duplicate suppression and application idempotency. QoS 1 is at-least-once; QoS 2 is not end-to-end exactly-once for AVIC WAL/Point Runtime.
4. Bounded Paho offline/in-flight queue (message count, bytes, expiry), plus bounded callback ring queue. No unbounded RAM growth.
5. Callback thread only copies bounded bytes/properties and releases Paho allocations; no IPC write or blocking Point Runtime call. Dedicated IPC writer handles backpressure.
6. Store-and-Forward history via Station Runtime WAL/durable spool. Broker ACK and `VOLATILE_ACCEPTED` are not durable receipt. Prove manual ACK after WAL receipt or implement replay/dedup semantics; otherwise do not claim no-loss.
7. Rust Supervisor sole process owner, authenticated bidirectional Worker IPC and direct Worker→Station Runtime Data Plane; remove Python adapter/launcher from production hot path after conformance migration.
8. Sparkplug B (Eclipse Tahu/protobuf) is a separate capability: NBIRTH/NDEATH, DBIRTH/DDEATH, metric type/timestamp/alias and conformance vectors. Not implemented in DEV267.
9. MQTT publish/commands stay disabled until Station Runtime Command Engine, fencing, idempotency, ACK/readback and authorization gates pass.

**Readiness:** DEV267 is `PROTOTYPE / LEGACY INTEGRATION PATH`. Its TLS server-auth read-only behavior is still not production Edge-to-Cloud or durable Store-and-Forward until mTLS/SecretStore, authenticated Supervisor ownership, direct Data Plane and WAL outbox acceptance are complete.


## DEV353 — TLS 1.2 server-auth implementation

- Paho MQTTAsync is built with OpenSSL enabled on Linux and Windows.
- C Worker requires an absolute CA PEM path and uses TLS 1.2 minimum, server certificate-chain verification and hostname verification. Plain TCP is rejected.
- Integration tests generate a short-lived local CA/server certificate, verify broker reconnect/resubscribe over TLS, verify telemetry delivery over TLS and assert hostname mismatch fails closed.
- mTLS/client certificate and private-key handoff via SecretStore remain blocked; this change does not promote MQTT to production.


Current implementation is pinned to Paho's TLS 1.2 profile (`MQTT_SSL_VERSION_TLS_1_2`). TLS 1.3 negotiation has not yet been validated and must not be claimed until a separate compatibility test passes.


### Диагностика создания Paho клиента

При отказе `MQTTAsync_create` Worker возвращает ограниченную диагностическую строку с числовым кодом Paho и фактически сформированным `ssl://` URI (без секретов). Код нужен для разделения ошибки аргументов/URI/инициализации библиотеки от последующего TLS handshake; он не меняет fail-closed поведение и не включает plaintext fallback.
