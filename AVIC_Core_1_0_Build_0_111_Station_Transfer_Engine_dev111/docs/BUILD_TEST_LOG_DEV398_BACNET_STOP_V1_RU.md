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


## DEV440 — legacy shutdown bypass закрыт

Дата: 2026-12-02

Повторная сверка BACnet/IP Worker с нормативной семантикой STOP v1 выявила, что обработчик всё ещё принимал старую команду `shutdown`, останавливал datalink и завершал процесс без correlated STOP_ACK. Это обходило обязательный Rust Supervisor STOP v1 flow и противоречило DEV361.

Исправление:
- `shutdown` теперь возвращает correlated `error / STOP_ACK_REQUIRED`;
- Worker не останавливает transport, не устанавливает stopping fence и не завершает процесс по legacy-команде;
- добавлен compiled-worker negative acceptance: после `shutdown` Worker остаётся жив, затем отклоняет malformed STOP и успешно завершает только корректный STOP v1 + stdin EOF;
- sequence test flow обновлён: legacy shutdown seq=2, invalid STOP seq=3, valid STOP seq=4.

Exact-head Linux/Windows build, simulator acceptance и Python regression должны быть запущены после изменения. На момент записи PASS не заявляется. Это source-level fix, не подтверждение полной Rust Supervisor production migration.


## DEV442 — удалён legacy exit-after lifecycle путь

После DEV440/DEV441 удалены неиспользуемые параметры exit_after/quit и ветвления выхода по legacy shutdown из BACnet/IP и общего Modbus C Worker main loop. Процесс завершает штатную работу по EOF Supervisor-owned IPC stdin после валидного STOP v1 ACK; legacy shutdown больше не управляет остановкой процесса.

Статус: source обновлён и прочитан обратно; C compiler / pytest / Linux+Windows exact-head CI после DEV442 ещё не подтверждены.
