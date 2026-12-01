# SNMP C Worker — DEV352 foundation

**Статус:** SPECIFIED / PARTIALLY IMPLEMENTED. Это не production-ready SNMP Worker.

## Нормативное размещение

SNMP реализуется отдельным C Worker под Rust Supervisor. Python adapter не является целевым runtime и не может использоваться как fallback. Worker обязан использовать общий `avic.driver.ipc` и тот же набор fencing identity: Artifact ID, Generation, Session ID, Epoch и Control Revision. Telemetry идёт непосредственно в Station Runtime Data Plane; команды проходят через Command Engine.

## Что реализовано в DEV352

- C11 BER definite-length TLV reader с проверками границ и отказом от indefinite/non-minimal length encodings.
- SNMPv2c GET request builder and response decoder: version/community, PDU, request-id correlation, error-status/index, OID equality and bounded VarBind value.
- OID encode/decode with arc-count and integer-overflow bounds.
- Worker executable `avic-snmp-c-worker` with framed `avic.driver.ipc` READY v1/heartbeat/configure/stop control harness; scope binds Installation/Project/Station/Artifact/Session/Driver/Worker/Generation/Epoch/Control Revision.
- CMake/CTest codec suite и CI pipeline для Linux, Windows и ASan/UBSan.

## Что НЕ реализовано

- Нет SNMP UDP transport или Station Runtime Data Plane client. Framed stdin/stdout is a development control harness only; it is not authenticated production IPC and is not registered with Rust Supervisor.
- Нет UDP GET polling, GETNEXT/GETBULK, retry/rate policy, walk engine или point bindings. The codec request-id/response correlation is a unit-tested primitive only.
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

**Готовность:** C BER/v2c codec and development control harness IMPLEMENTED.

- Exact HEAD `64723b8444be39729bf500a0bc6776aa0b5a8a21`: Linux CMake build + CTest + fenced IPC smoke PASSED; Linux ASan/UBSan build + CTest PASSED; Windows CMake configure/build + CTest + fenced IPC smoke PASSED.
- After that validated HEAD, the smoke harness was expanded to test graceful shutdown and stale fencing for Installation/Project/Station/Driver/Worker/Artifact/Generation/Session/Epoch/Control Revision; workflow triggers were updated to include the harness.
- Current branch HEAD `b162d97a250a21b26e73200501bde7b5b42969ca`: Architecture Gate and SNMP CI rerun are pending. Do not carry forward the earlier PASS as exact-HEAD validation until this run completes.
- UDP polling, SNMPv3, Trap/Inform, production Supervisor/Station Runtime integration and production acceptance remain NOT IMPLEMENTED.
