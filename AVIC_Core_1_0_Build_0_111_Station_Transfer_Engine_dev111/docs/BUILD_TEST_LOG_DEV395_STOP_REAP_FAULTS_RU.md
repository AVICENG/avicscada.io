# AVIC Core — DEV394/395: STOP v1 bounded reap and fault checks

Дата: 2026-12-02
PR: #124 (Draft)

## DEV394 — исправление гонки после STOP ACK

После подтверждённого STOP v1 ACK Supervisor больше не делает единственную немедленную проверку `try_wait()`. Он ждёт завершения процесса по монотонному deadline (2 секунды), проверяя состояние с коротким интервалом. ACK не считается доказательством завершения процесса.

Если Worker не завершился после закрытия Host Control pipe до истечения deadline, Supervisor переводит Worker в Quarantined и применяет существующий OS containment cleanup. Это не ослабляет требование точной проверки ACK и OS process identity.

Также добавлена проверка уже поставленных в mailbox дополнительных кадров: повторный STOP ACK или неожиданный trailing frame приводит к quarantine, а не игнорируется.

## DEV395 — fault fixtures и интеграционные проверки

Test-only `avic-host-test-worker` получил два режима:
- `--delay-exit-75ms`: после EOF Host Control pipe задерживает завершение на 75 мс;
- `--duplicate-stop-ack`: отправляет второй STOP ACK для той же попытки.

Интеграционные тесты:
- валидный correlated STOP ACK + проверка process identity + delayed exit/reap;
- проверка, что Supervisor действительно ждёт задержанный EOF-triggered exit, но укладывается в deadline;
- duplicate STOP ACK должен приводить к ошибке и WorkerLifecycleState::Quarantined;
- существующий тест остановки во время незавершённого startup ACK сохранён.

Architecture Gate требует bounded reap helper и обе регрессионные проверки.

## Ограничения

- Duplicate ACK проверяется среди кадров, уже принятых в Supervisor mailbox на момент подтверждения. Полная проверка позднего duplicate до EOF требует отдельного drain-until-EOF протокольного шага; этот сценарий не объявляется доказанным только данным изменением.
- Quarantine cleanup всё ещё опирается на OS containment termination; Windows/Linux process-tree fault injection и доказательство bounded OS reap остаются обязательными.
- CI exact HEAD и локальные cargo test не завершены на момент записи.
- Все C Workers, кроме Modbus TCP/RTU foundation, ещё не доказали STOP v1 parity. PR #124 не готов к merge.

## Матрица

| Проверка | Статус |
|---|---|
| Monotonic bounded post-ACK wait | IMPLEMENTED |
| Delayed EOF exit integration fixture | IMPLEMENTED; CI pending |
| Duplicate ACK already in mailbox | IMPLEMENTED; CI pending |
| Late duplicate after first ACK / before EOF | OPEN |
| OS containment fault injection Windows/Linux | NOT TESTED |
| STOP v1 parity across all C Workers | NOT IMPLEMENTED |
| Hardware acceptance | NOT TESTED |

PR #124 остаётся Draft.
