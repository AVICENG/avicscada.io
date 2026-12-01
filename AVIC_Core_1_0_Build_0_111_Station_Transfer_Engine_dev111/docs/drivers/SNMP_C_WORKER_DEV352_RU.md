# SNMP C Worker — DEV352 foundation

**Статус:** SPECIFIED / PARTIALLY IMPLEMENTED. Это не production-ready SNMP Worker.

## Нормативное размещение

SNMP реализуется отдельным C Worker под Rust Supervisor. Python adapter не является целевым runtime и не может использоваться как fallback. Worker обязан использовать общий `avic.driver.ipc` и тот же набор fencing identity: Artifact ID, Generation, Session ID, Epoch и Control Revision. Telemetry идёт непосредственно в Station Runtime Data Plane; команды проходят через Command Engine.

## Что реализовано в DEV352

- C11 BER definite-length TLV reader с проверками границ и отказом от indefinite/non-minimal length encodings.
- Базовый parser SNMP message envelope: version, community slice, PDU type, request-id, error-status, error-index и VarBindList bounds.
- OID decoder с ограничением количества arcs и проверкой переполнения.
- Ограниченный decoder поддерживаемых BER value tags.
- CMake/CTest codec suite и CI pipeline для Linux, Windows и ASan/UBSan.

## Что НЕ реализовано

- Нет SNMP UDP transport, C Worker executable, Supervisor registration/READY handshake или IPC integration.
- Нет GET/GETNEXT/GETBULK polling, request correlation, retries, walk engine или point bindings.
- Нет SNMPv3 USM authPriv; community credentials не подключены к SecretStore.
- Нет Trap/Inform receiver, deduplication или durable event acknowledgement.
- SET отключён и не реализован.
- Нет аппаратного/реального agent acceptance, soak, fuzz corpus или production readiness.

## Следующие обязательные срезы

1. Завершить BER parser negative/fuzz tests и VarBind decoder.
2. Реализовать UDP read-only SNMPv1/v2c GET/GETNEXT/GETBULK с request-id correlation, bounds, rate limits и timeout semantics.
3. Подключить общий IPC identity/fencing, Supervisor READY и direct Station Runtime Data Plane ingress.
4. Реализовать SNMPv3 USM authPriv с secure secret delivery и replay protection.
5. Добавить traps/informs с bounded queues и durable event semantics.
6. SET только после Command Engine integration, RBAC/lease/interlock и readback semantics.

**Готовность:** codec foundation IMPLEMENTED; codec tests are pending exact-HEAD CI; complete SNMP Worker and runtime integration NOT IMPLEMENTED.