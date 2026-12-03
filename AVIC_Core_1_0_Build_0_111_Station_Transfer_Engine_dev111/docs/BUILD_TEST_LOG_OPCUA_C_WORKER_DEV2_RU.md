# OPC UA C Worker — DEV2 build/test log

Дата: 2026-12-03

Статус: **SOURCE IMPLEMENTED / BUILD AND CI NOT VERIFIED**.

## Добавлено

- Новый target `native-workers/opcua-c-worker`, отдельный C executable.
- CMake build на C11, Jansson закреплён на v2.14.1; Windows использует RPC UUID API, Linux — libuuid.
- Bounded 4-byte big-endian length-prefix IPC, максимальный frame 1 MiB, duplicate JSON key rejection.
- Проверка обязательных envelope полей, contract/version, UUID, monotonic incoming sequence, generation и immutable scope.
- Handshake `initialize → ready` требует `handshake_version=1` и `driver_id=opcua`.
- Configure принимает только ограниченный набор ключей; private key/password/token поля не передаются. Сертификаты представлены Host-issued opaque references, а не путями файлов.
- Endpoint parser проверяет opc.tcp scheme, authority, userinfo rejection и порт 1..65535.
- SecurityPolicy строго allowlist: Basic256Sha256, Aes128_Sha256_RsaOaep, Aes256_Sha256_RsaPss; SecurityPolicy None и неизвестные URI отклоняются.
- STOP v1 требует ровно `stop_version` и `lifecycle_attempt_id`; ответ — `stop_ack` с correlation на STOP message ID и тем же attempt ID. После ACK Worker принимает только EOF; любой trailing byte приводит к ненулевому exit.
- `start` намеренно возвращает `OPCUA_ENGINE_NOT_LINKED`: пока open62541 Session engine не встроен, Worker не выдаёт ложный RUNNING.
- Добавлен Python stdlib CTest, проверяющий initialize/ready, configure, STOP ACK correlation, точный STOP payload и EOF.

## Важные ограничения

Это DEV2 lifecycle shell, а не протокольный драйвер. Он ещё не подключается к OPC UA серверу и не реализует SecureChannel, Session, Browse, Read, Subscriptions или Data Plane telemetry. Команда start fail-closed. Никакой production capability или deployability не заявляется.

## Проверки

- Исходники и CMake добавлены в ветку `work/opcua-c-worker-dev1`.
- Локальный CMake configure/build/CTest в этой среде не запускался.
- Linux CI: **NOT YET CI-ACCEPTED**.
- Windows CI: **NOT YET CI-ACCEPTED**.
- Hardware/interoperability: не запускались.

## Следующий этап DEV3

Сделать strict config/schema + certificate/trust provisioning interface с реальной Host-issued credential handoff, затем DEV4 подключить open62541 Secure Session и интеграционные Browse/Read тесты. До DEV6 нельзя включать production telemetry publication.
