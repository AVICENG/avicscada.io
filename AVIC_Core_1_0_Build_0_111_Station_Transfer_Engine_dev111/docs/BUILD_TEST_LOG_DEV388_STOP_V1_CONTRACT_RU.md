# AVIC Core — DEV388: STOP v1 acknowledgement contract

Дата: 2026-12-02
PR: #124 (Draft)

## Причина

Аудит текущего Rust Supervisor выявил, что `ManagedWorker::stop()` переводит lifecycle в `Stopping`, после чего сразу вызывает OS containment termination и `wait()`. В этом пути нет обязательного STOP request / точного STOP ACK. Нельзя считать такое завершение graceful STOP v1.

## Реализация DEV388

Добавлен `rust/avic-system-runtime/src/worker_stop.rs` и экспортирован через `lib.rs`.

Контракт принимает только:
- IPC kind `stop_ack`;
- точный trusted WorkerScope;
- ожидаемый Generation;
- точный correlation_id текущего STOP request;
- payload ровно из двух полей: `stop_version=1`, `lifecycle_attempt_id`;
- UUID lifecycle attempt, совпадающий с текущей попыткой.

Отвергаются:
- чужой Worker/scope;
- устаревший Generation;
- отсутствующий/чужой correlation ID;
- другой message kind;
- неизвестные/лишние payload fields;
- неподдерживаемая версия STOP;
- чужой или некорректный lifecycle attempt ID.

Контракт намеренно не принимает PID из Worker ACK. Process identity проверяется Supervisor по удерживаемому OS process handle/creation token/executable identity, а не по самодекларации Worker.

## Тесты, добавленные в исходник

- exact STOP v1 ACK accepted;
- wrong kind / correlation rejected;
- stale generation / foreign scope rejected;
- wrong lifecycle attempt / extra payload fields rejected;
- unsupported version / invalid attempt UUID rejected.

## Важное ограничение

DEV388 — contract foundation only. Он пока **не подключён** к `ManagedWorker::stop()`, не отправляет STOP request, не выполняет ACK wait и не доказывает bounded process-tree reap после ACK. Текущий `stop()` остаётся принудительным containment termination. Это открытый Gate A blocker, не закрытая функциональность.

Следующий вертикальный срез:
1. добавить STOP request envelope с correlation ID + lifecycle_attempt_id;
2. проверить process identity до отправки и после ACK;
3. принять только точный ACK на ожидающий correlation/attempt/Generation;
4. bounded wait/reap после ACK;
5. потерянный ACK, выход до ACK, повторный ACK, чужой ACK, неверный attempt и reap timeout переводят процесс в Quarantined и запускают bounded containment cleanup;
6. реализовать одинаковый STOP v1 в каждом C Worker и тестовом worker, затем Windows/Linux fault-injection.

## Статус проверки

Exact-head GitHub Actions для DEV388 ещё не завершились на момент фиксации. Локальный cargo test не запускался в этой сессии. Никаких passed результатов не заявляется.

| Gate | Статус |
|---|---|
| STOP v1 ACK schema / strict validator | IMPLEMENTED |
| Negative unit tests | IMPLEMENTED, CI pending |
| ManagedWorker STOP request/ACK integration | NOT IMPLEMENTED |
| OS process identity binding around ACK | NOT IMPLEMENTED |
| Bounded reap after ACK | NOT IMPLEMENTED |
| Quarantine on lost/invalid ACK and reap timeout | Existing containment foundation; STOP-specific integration NOT IMPLEMENTED |
| C Worker STOP v1 parity | NOT IMPLEMENTED |
| Windows/Linux fault-injection acceptance | NOT TESTED |

PR #124 остаётся Draft. Архитектурные ворота не ослабляются.
