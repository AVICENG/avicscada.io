# AVIC Core — DEV392/393: STOP v1 в Rust Supervisor

Дата: 2026-12-02
PR: #124 (Draft)

## Изменение lifecycle

Для WorkerSpec с production initial_config Rust Supervisor теперь выполняет STOP v1, а не немедленный OS kill:

1. Переводит lifecycle в STOPPING и очищает уже накопленный inbound mailbox.
2. Снимает OS ProcessIdentity до STOP: PID + process start token/creation time + executable SHA-256, полученные через OS process APIs.
3. Формирует STOP v1 request с уникальными для Worker Generation/outbound sequence message_id и lifecycle_attempt_id.
4. Регистрирует ровно одну ожидаемую STOP attempt, отправляет framed avic.driver.ipc v1 request и ждёт завершения bounded writer operation.
5. Принимает только stop_ack с точным WorkerScope, Generation, correlation_id, stop_version=1 и lifecycle_attempt_id.
6. Сравнивает OS ProcessIdentity до и после ACK. PID из Worker payload не используется и не принимается.
7. Только после проверки ACK закрывает outbound control pipe. Worker должен завершиться на EOF; Supervisor ждёт завершения I/O threads в пределах общей 2-second deadline и проверяет OS process exit/reap.
8. Любой timeout, ранний exit, чужой/повторный/неверный ACK, изменение process identity или reap failure переводит Worker в Quarantined и запускает containment cleanup. Quarantine state устанавливается до OS cleanup, поэтому ошибка containment не делает процесс restart-eligible.

STOP ACK не считается доказательством завершения процесса: окончательный STOPPED выставляется только после OS exit/reap.

## Startup race

STOP v1 разрешён и во время startup. Коррелированные READY/configured/RUNNING ответы на ранее отправленные startup requests дренируются и не принимаются за STOP ACK. STOP ACK валидируется отдельным pending attempt и может быть принят до StartupPhase::Complete.

## Data Plane ordering

Linux UDS endpoint теперь деактивируется до STOP handshake; Windows Named Pipe endpoint уже деактивировался до STOP. Для stop-all сначала закрывается admission всех endpoint, затем начинается остановка процессов.

## Worker implementations

- Modbus TCP и Modbus RTU (два разных executable) отвечают строгим STOP v1 ACK, закрывают protocol transport и остаются живы до EOF control pipe. Так Supervisor может проверить OS identity после ACK и до reap.
- Rust test Worker реализует тот же ACK/EOF lifecycle.
- Старый `shutdown` C Worker command оставлен только как transitional compatibility; production Supervisor использует STOP v1.
- Для WorkerSpec без production initial_config сохранён старый forced-stop путь для test/legacy fixtures. Он не является production lifecycle path.

## Tests

Добавлен Rust integration test `tests/worker_stop_v1.rs`:
- STOP после полного initialize/configure/start;
- STOP сразу после запуска, пока startup ACK ещё in-flight;
- exact correlated ACK, OS process identity unchanged, control-pipe EOF и процесс reaped.

DEV388 strict ACK validator tests остаются. Architecture Gate требует Supervisor STOP integration markers и end-to-end integration test. Modbus C Worker compiled test проверяет malformed STOP rejection и точный ACK.

## Открытые проверки

- Exact-head Rust/Linux и Rust/Windows CI ещё должны подтвердить компиляцию, rustfmt и тесты.
- Нужны fault-injection integration tests: lost ACK, exit-before-ACK, duplicate ACK, wrong correlation, wrong attempt, containment failure, reap timeout.
- Нужно распространить STOP v1 на BACnet/IP, BACnet MS/TP, KNX, MQTT, SNMP и все остальные C Workers; один Modbus responder не доказывает общий worker parity.
- Требуется проверить production registry/WorkerSpec: ни один operational C Worker не должен попадать в compatibility path с initial_config=None.
- Physical Windows process containment/COM and Linux serial tests remain separate.

| Проверка | Статус |
|---|---|
| Rust STOP v1 ACK validator | IMPLEMENTED |
| Rust Supervisor STOP request/ACK | IMPLEMENTED |
| Process identity before/after ACK | IMPLEMENTED |
| EOF-driven bounded reap | IMPLEMENTED |
| Quarantine before containment cleanup | IMPLEMENTED |
| Startup-in-flight handling | IMPLEMENTED |
| Positive Rust integration tests | ADDED; CI pending |
| STOP fault injection matrix | NOT COMPLETE |
| STOP v1 parity across all C Workers | NOT COMPLETE |
| Exact-head Linux/Windows CI | PENDING |

PR #124 остаётся Draft. Production readiness и завершённость всей STOP fault-injection матрицы не заявляются.
