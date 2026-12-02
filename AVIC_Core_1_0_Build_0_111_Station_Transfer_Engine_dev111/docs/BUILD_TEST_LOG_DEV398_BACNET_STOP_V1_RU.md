# AVIC Core — DEV398: BACnet/IP C Worker STOP v1

Дата: 2026-12-02
PR: #124 (Draft)

## Изменение

BACnet/IP C Worker теперь реализует STOP v1 вместо старого ответа `status/STOPPED`:

- принимает только payload ровно из `stop_version=1` и UUID `lifecycle_attempt_id`;
- некорректный/лишний payload получает `error / INVALID_STOP`, без ложного ACK;
- при валидном запросе останавливает BACnet stack/datalink, сбрасывает started state и ставит terminal stopping fence;
- отправляет ровно один `stop_ack` с тем же `lifecycle_attempt_id`; общий response envelope коррелирует ответ с исходным request `message_id`;
- после ACK не принимает новые IPC requests и ожидает EOF Host Control stdin; Supervisor отвечает за drain stdout, identity verification и process reap.

Старый `shutdown` оставлен только как transitional legacy command; он не заменяет STOP v1.

## Acceptance

В cross-platform BACnet/IP Worker CI script добавлен STOP handshake:
- malformed STOP отвергается как `INVALID_STOP`;
- корректный STOP возвращает exact `stop_ack`, correlation ID и attempt ID;
- Worker не завершается до закрытия stdin;
- после EOF Worker завершается с кодом 0.

Linux pinned `bacserv` simulator integration теперь выполняет STOP v1 после успешных ReadProperty ACK и BACnet Error проверок, затем закрывает stdin и проверяет чистый exit.

Architecture Gate требует C responder, negative/positive IPC acceptance и STOP v1 в live simulator integration.

## Статус и ограничения

| Gate | Статус |
|---|---|
| BACnet/IP strict STOP v1 responder | IMPLEMENTED |
| Invalid payload / exact ACK / correlation / EOF tests | IMPLEMENTED; CI pending |
| Live BACnet simulator STOP after ReadProperty | IMPLEMENTED; Linux CI pending |
| Rust Supervisor STOP v1 drain/identity/reap | IMPLEMENTED foundation; exact-head CI pending |
| Windows/Linux process-tree fault injection | NOT TESTED |
| BACnet MS/TP STOP v1 | NOT IMPLEMENTED (worker remains non-operational foundation) |
| All other C Worker STOP parity | NOT IMPLEMENTED |
| Physical Trend IQ3 acceptance | NOT TESTED |

BACnet/IP не объявляется production-ready: discovery/read breadth, COV/segmentation/BBMD, SecretStore, binary Data Plane integration and hardware acceptance remain separate gates. PR #124 remains Draft.
