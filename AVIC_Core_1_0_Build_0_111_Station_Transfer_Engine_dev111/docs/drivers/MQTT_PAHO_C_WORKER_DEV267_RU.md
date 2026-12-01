# MQTT Paho C Worker — DEV267

## Назначение

Отдельный C Worker на Eclipse Paho MQTT C 1.3.16. Он принимает MQTT-телеметрию по подпискам и передаёт события через avic.driver.ipc v1. По нормативной архитектуре от 01.12.2026 Rust Supervisor — единственный владелец process lifecycle; Rust Station Runtime владеет Point/Signal Runtime. Существующая Python adapter/launcher интеграция — переходный legacy path, не целевая архитектура.

## Реализовано в DEV267

- Paho MQTT Async C client, отдельный executable.
- AVIC IPC handshake, scope identity, generation fencing, входная sequence validation и correlated responses.
- MQTT 3.1.1 subscriptions по настроенным topic filters, QoS 0/1/2.
- DEV351: явный transport_security profile: tls либо plaintext-test; plaintext разрешён только для loopback host (localhost, 127.0.0.1, ::1). Удалённый plaintext broker отвергается fail-closed.
- DEV351: Paho MQTTAsync SSL transport с TLS 1.2 minimum, CA trust file, enableServerCertAuth=1 и verify=1 для проверки цепочки сертификата и hostname.
- DEV351: OpenSSL включён в Paho static build (paho-mqtt3as-static); Windows OpenSSL фиксируется vcpkg manifest baseline + exact port version.
- DEV351: добавлены Linux/Windows CI и TLS Mosquitto acceptance tests: trusted CA/hostname succeeds; hostname mismatch must fail.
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
- DEV351 пока реализует только TLS server authentication по CA bundle. mTLS client certificate/private key, username/password и SecretStore-backed secure handoff ещё НЕ реализованы и должны оставаться выключенными.
- CA bundle path — публичный trust material, не секрет; он должен поступать из доверенной package/config policy. Raw credentials/keys запрещены в JSON IPC, argv, environment и логах.
- MQTT 5.0 пока не включён в C Worker; Driver Manager явно отклоняет MQTT 5.0.
- Бинарные MQTT payloads не публикуются в Point Runtime; требуется UTF-8 текст.
- Discovery и MQTT publish/control отсутствуют.
- Добавлены native negative-config checks (MQTT 5.0, TLS, QoS/port range) и Mosquitto broker restart → automatic reconnect → resubscribe → Point Runtime sample acceptance для Linux/Windows CI.
- Queue overflow fault injection, long broker soak, certificate rotation, mTLS/SecretStore handoff и hardware broker acceptance остаются незакрыты.
- Завершение Paho disconnect lifecycle под интенсивным трафиком требует отдельного soak/fault-injection подтверждения.
- Наличие сборки не означает готовность драйвера. DEV351 остаётся DRAFT до exact-HEAD Linux/Windows CI, TLS positive/negative acceptance, soak, security review и отдельной миграции lifecycle на Rust Supervisor / Data Plane на Station Runtime.

## Дополнение по DEV267f CI

- Linux CMake configure/build прошёл; Mosquitto-to-Point-Runtime integration: **2 passed**.
- Windows MSVC configure прошёл, но компиляция Worker остановилась: `jansson.h` не найден в include path цели. В CMake добавлены публичный generated include и source include каталоги Jansson.
- Отключена ненужная сборка upstream Jansson test suite в составе Worker build.
- Новый CI на DEV268c должен подтвердить Windows build и свежие IPC lifecycle/timestamp checks.

## DEV268d — расширение Windows acceptance

Windows CI теперь устанавливает закреплённый Mosquitto 2.1.4 из официального Windows installer с SHA-256 verification, запускает изолированный localhost broker и выполняет полный `tests/test_mqtt_c_worker_dev267.py`, включая MQTT publish → native C Worker → IPC → Point Runtime. Это закрывает разрыв, при котором Windows ранее проверял только handshake.

## CI gates

Linux job строит Worker и запускает Mosquitto round-trip до Point Runtime. Windows job строит MSVC executable и проверяет IPC handshake/shutdown. Полные результаты фиксируются в DEV267 build test log после завершения workflow.


## DEV268p — CI broker lifecycle correction

The DEV268o CI attempt exposed that a background Mosquitto process cannot be started in one workflow step and relied upon in a later step: GitHub-hosted runner cleanup terminates orphan processes between steps. Windows readiness passed, but the following TCP preflight failed with connection refused. Linux also could not open a broker config stored under the workspace path.

The workflow now keeps broker startup, readiness checks, native Worker tests, log collection and broker shutdown in one step on both operating systems. Linux broker config is moved to `/etc/mosquitto/avic-ci.conf` with readable permissions. This is a CI harness correction, not a promotion of MQTT driver status. Reconnect, subscription rejection and soak/fault-injection gates remain open.

## DEV351 — TLS transport security increment (не принят до CI)

- Paho MQTT C собирается с OpenSSL; TLS async static target используется вместо plaintext-only target.
- Для TLS профиля Worker использует ssl://, CA trust file, TLS 1.2 minimum, обязательную server certificate validation и hostname verification.
- plaintext-test разрешён только для loopback; удалённый broker без TLS не допускается.
- tls_ca_file должен быть абсолютным путём к существующему regular file. Путь не является секретом; private key/credentials по-прежнему запрещены.
- Добавлены тесты fail-closed для удалённого plaintext, неизвестного security profile и отсутствующего CA, а также TLS broker acceptance с trusted CA и negative hostname mismatch.
- Windows OpenSSL фиксируется vcpkg baseline ed403b337098c6dab8fbdf4dfdba9ec89612eb27, OpenSSL 3.6.5#2.
- **Ограничение:** mTLS, credential rotation, SecretStore handoff, MQTT 5.0, Sparkplug B и publish/uplink не реализованы. TLS support в этом increment не означает production-ready MQTT.