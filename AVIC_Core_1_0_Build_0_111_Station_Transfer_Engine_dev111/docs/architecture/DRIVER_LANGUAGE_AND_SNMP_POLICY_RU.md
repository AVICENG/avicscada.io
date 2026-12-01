# Политика протокольных драйверов AVIC — C Workers

**Статус:** обязательное архитектурное решение, 2026-12-01.

## Норма

Все промышленные протокольные драйверы AVIC реализуются как отдельные нативные C Workers. Исключений по языку нет. KNX реализуется только как KNXnet/IP C Worker; USB/UART/TPUART и KNX Secure не входят в первую поставку. SNMP также реализуется как отдельный C Worker. Python остаётся Engineering Plane и не запускает протокольные драйверы.

Rust Supervisor — единственный владелец жизненного цикла процессов: spawn, process identity, READY, watchdog, stop, restart, fencing и reap. Station Runtime — владелец Point Runtime, FBD Scheduler, Command Engine и Data Plane ingress. Supervisor не является горячим транзитным узлом телеметрии.

## Общий контракт каждого C Worker

- Одинаковый `avic.driver.ipc` bidirectional contract; никакого собственного обходного канала в Station Runtime.
- Worker identity включает Installation/Project/Station/Driver Instance/Worker/Artifact/Generation/Session/Epoch/Control Revision.
- Старые generation/session/epoch/revision отклоняются fail-closed.
- Ограниченные очереди, bounded parsing, лимиты размера и времени, backpressure и fairness.
- Телеметрия идёт непосредственно в Station Runtime Data Plane; контроль жизненного цикла — через Rust Supervisor.
- Команды идут только через Station Runtime Command Engine с LEASE → ARB → VALID, fencing, interlock и ACK/readback separation.
- Любая неоднозначность исхода команды отражается как uncertain; автоматический повтор физической записи запрещён без доказанной идемпотентности.
- Linux и Windows — обязательные цели; CI, fuzz/negative tests, ASan/UBSan и protocol simulator/hardware acceptance.
- Ни один драйвер не считается production-ready по наличию codec или успешной компиляции.

## SNMP — этапы реализации

1. **DEV352 foundation:** C11 BER/TLV codec, strict SNMP message/PDU parsing, OID/value decoding, bounded parser tests. Это только протокольный фундамент, не рабочий SNMP Worker.
2. **Read-only engine:** SNMPv1/v2c GET/GETNEXT/GETBULK polling, response correlation by request-id, retries/timeouts/rate limits, typed point mapping, quality and source metadata.
3. **SNMPv3:** USM authPriv (auth + privacy), engine boots/time synchronization, replay protection. Секреты только через SecretStore/secure session delivery; community strings не хранить в открытой конфигурации.
4. **Notifications:** Trap receiver и Inform handling с bounded queues, deduplication, durable event acknowledgement before source ACK where applicable.
5. **Control:** SET только через Command Engine, явная RBAC/lease/interlock policy; protocol response не равен физическому readback.

## SNMP safety defaults

- Первичный режим — read-only. SET отключён до Command Engine integration and acceptance.
- SNMPv1/v2c community — секрет, не логируется и не включается в обычные артефакты.
- SNMPv3 authPriv является целевым режимом для защищённых сетей; отсутствие v3 не маскируется поддержкой v2c.
- Ограничить packet size, OID arcs, varbind count, walk depth, outstanding requests, polling rate, retries и per-device queue.
- Нельзя допускать, чтобы медленный/сломанный агент или SNMP storm блокировал другие Worker/Station pipelines.

## Миграция

Старые Python SNMP adapters/launchers не удаляются до инвентаризации, маркировки `legacy/non-executing`, миграции catalog/DriverManager, conformance tests и подтверждённого отсутствия runtime fallback. Никакой Python fallback после включения C Worker.
## MQTT — C Worker only

MQTT реализуется отдельным Paho MQTTAsync C Worker. DEV267 существует как ранний read-only MQTT 3.1.1 anonymous TCP prototype, но он не является production-ready: TLS/SecretStore, MQTT 5.0, Rust Supervisor lifecycle, direct Station Runtime Data Plane, durable Store-and-Forward and Sparkplug B acceptance отсутствуют.

Production profile: TLS 1.2+ с hostname/CA validation, mTLS для контроллеров как целевой профиль, SecretStore secure handoff, QoS 0/1/2 с dedup/idempotency, persistent sessions, bounded offline/in-flight buffers, reconnect/backoff, source timestamp/quality and explicit stale handling. Raw secrets запрещены в IPC JSON, argv, environment и logs.

MQTT callbacks не выполняют IPC/Point Runtime I/O. Они копируют данные в bounded ring buffer и освобождают Paho memory; отдельный writer thread делает IPC. Store-and-Forward истории принадлежит Station Runtime WAL, а не Paho RAM buffer. Broker ACK не равен durable WAL receipt. Sparkplug B (Tahu/protobuf, Birth/Death, typed metrics) — отдельный acceptance gate; publish/SET выключены до Command Engine integration.

До закрытия перечисленных gates DEV267 маркируется `PROTOTYPE / LEGACY INTEGRATION PATH`, а не промышленный MQTT runtime.
