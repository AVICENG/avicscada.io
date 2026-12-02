# AVIC Core — DEV396: STOP v1 drain through stdout EOF

Дата: 2026-12-02
PR: #124 (Draft)

## Изменение

DEV395 обнаружил предел проверки дубликатов, ограниченной только текущим mailbox. DEV396 закрывает этот пробел в STOP v1 path:

1. После точного STOP ACK Supervisor закрывает только Host Control stdin (последний outbound sender), но сохраняет stdout reader и inbound receiver.
2. Supervisor продолжает читать и валидировать все последующие Worker frames до EOF stdout.
3. Любой frame после первого STOP ACK — duplicate ACK, неизвестный kind или иной ответ — считается protocol violation; Worker переводится в Quarantined и containment cleanup запускается.
4. Только после EOF Supervisor ждёт завершения процесса по монотонному deadline, затем закрывает/соединяет I/O threads и фиксирует Stopped.
5. Тайм-аут drain или reap приводит к quarantine; ACK не подменяет факт завершения процесса.

В `dispatch_inbound` теперь различаются timeout/empty queue и реальный channel disconnect (stdout EOF) через `inbound_eof`. Ранее `.ok()` скрывал это различие.

## Fault fixture

Test-only Worker отправляет первый корректный STOP ACK, ждёт 20 мс и отправляет второй ACK той же попытки, затем читает EOF и выходит. Это проверяет именно поздний duplicate после того, как Supervisor уже получил первый ACK.

Отдельный режим задерживает выход после EOF на 75 мс, проверяя bounded reap.

## Тесты и Gate

- `production_worker_stop_v1_ack_is_correlated_identity_bound_and_reaped`: correlated ACK, process identity и delayed EOF exit.
- `production_worker_duplicate_stop_ack_is_quarantined`: поздний duplicate ACK должен быть отвергнут во время drain-to-EOF.
- Architecture Gate требует drain-through-EOF state, close-input step, bounded reap helper и интеграционные тесты.

## Границы

- Windows/Linux exact-head CI ещё не завершён; локальный cargo test не запускался в этой сессии.
- OS containment failure injection (TerminateJobObject/process-group kill отказ, PID reuse/TOCTOU, зависший reap) остаётся отдельным блокером.
- C Worker STOP v1 parity для всех протоколов ещё не доказана. Modbus TCP/RTU — единственная пара с responder foundation; остальные workers остаются gated.
- PR #124 остаётся Draft.

| Gate | Статус |
|---|---|
| STOP ACK strict schema / correlation / scope / generation / attempt | IMPLEMENTED |
| Process identity check before/after ACK | IMPLEMENTED |
| Close stdin, drain stdout through EOF | IMPLEMENTED |
| Late duplicate ACK rejection | IMPLEMENTED in integration fixture; CI pending |
| Bounded post-EOF process wait | IMPLEMENTED |
| Windows/Linux containment fault injection | NOT TESTED |
| All C Worker STOP parity | NOT IMPLEMENTED |
| Hardware acceptance | NOT TESTED |
