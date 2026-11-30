# DEV346 — Rust Station Runtime Foundation

Дата: 30.11.2026  
Статус: первый кодовый этап; acceptance ожидается  
Ветка: `runtime/station-runtime-foundation-dev346`

## 1. Архитектурная сверка до изменения

Обязательные источники:
- `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`, разделы 2–6, 8–10, 11–14.
- `docs/architecture/ARCHITECTURE_CHANGE_GATE_RU.md`.

Затронутые компоненты:
- Rust Station Runtime — lifecycle skeleton и single-writer Point/Signal state.
- Canonical Point/Signal envelope — версия схемы 1.
- Rust Supervisor / Host Control — только существующая соседняя граница; код Host Control не изменяется данным этапом.

## 2. Что реализовано в DEV346

В `rust/avic-system-runtime/src/station_runtime.rs` добавлен отдельный модуль Station Runtime:

- явное состояние `Prepared → Running → Stopped / Faulted`;
- явный переход `Running → Faulted`, после которого публикация точек запрещена;
- восстановление из `Stopped` или `Faulted` только через строго новое Generation с очисткой старых point values;
- generation-aware подготовка следующего поколения только после остановки текущего;
- single-writer API на эксклюзивном `&mut self`, без глобальной блокировки;
- канонический PointValue v1: typed JSON value, quality, source/receive/server timestamps, source_id, generation, sequence, status_flags, schema_version;
- source timestamp остаётся `None`, если источник его не предоставил;
- отклонение сообщений с чужим generation или не возрастающим sequence;
- snapshots возвращаются как согласованные копии;
- смена поколения очищает значения предыдущего поколения;
- модуль не импортирует Host Control и не управляет OS processes.

## 3. Архитектурные запреты и границы

DEV346 НЕ реализует:
- Canonical FBD IR execution, scheduler/tick engine и stateful FBD blocks;
- Command Engine / OWN, Access Lease, Priority Array, physical output dispatch или Readback Verification;
- Worker Data/Command IPC и Station Protocol;
- Station Artifact validation/signature/publication;
- atomic Hot Reload, state migration, rollback;
- persistence/checkpoint/journal для Point/Signal;
- cross-process snapshots, shared memory, lock-free queues или транспорт.

Нельзя подключать реальные C Workers к этому PointStore напрямую: для этого сначала нужен отдельный версионируемый Worker ↔ Station Runtime contract и command path через OWN. Supervisor не должен проксировать значения.

## 4. Инварианты Point/Signal v1

1. Только активный Runtime generation принимается.
2. Sequence каждого point строго возрастает в рамках поколения.
3. BAD/UNCERTAIN/COMM_LOST хранятся как отдельные качества; транспортная ошибка не повышает качество.
4. Source timestamp не синтезируется из receive/server timestamp.
5. Snapshot согласован внутри single-writer владельца.
6. Значение старого поколения не переносится при подготовке нового поколения.

## 5. Проверки

Unit tests добавлены для:
- публикации только в Running;
- stale generation rejection;
- stale sequence rejection;
- generation switch только после Stop и очистки старого snapshot;
- отсутствия fabricated source timestamp;
- перехода в Faulted, блокировки публикации и восстановления только с новым Generation;
- запрета Faulted transition вне Running.

Точные результаты Rust CI и Core CI фиксируются после выполнения на HEAD DEV346. До этого статус — pending, не PASS.

## 6. Следующие обязательные этапы

1. Полный Point/Signal schema contract и quality mapping per driver.
2. Quality/sequence loss semantics, bounded ingress delivery, quarantine/dead-letter и per-source fairness.
3. Worker Data/Command IPC contract и независимый Station Protocol.
4. Command Engine / OWN state machine и ACK/Readback separation.
5. Station Artifact validation и FBD IR deterministic execution.
6. Persistence/recovery, atomic activation и hot reload только после доказательства migration/fencing.

## 7. Статус готовности

**Station Runtime foundation: частичная реализация.** Это не production Station Runtime и не готовый контроллер. Реализованы только lifecycle skeleton и generation-fenced in-memory Point/Signal foundation. Код, tests, CI и эксплуатационная документация должны быть приняты вместе.


## CI feedback and correction

Initial CI run #310 on the first DEV346 HEAD found only Rustfmt differences in `lib.rs` module ordering and `station_runtime.rs` line wrapping. The source was reformatted in follow-up commits. This is a formatting failure, not a test result; Rust tests and Clippy were skipped on that Linux job. The corrected HEAD still requires a fresh Linux + Windows CI run before any PASS claim.


## 8. Обязательная целевая модель Embedded и Site HA

После архитектурного решения `AVIC_SITE_HA_ARCHITECTURE_RU.md` Station Runtime обязан поддерживать:
- один и тот же Station Artifact / FBD semantics на AVIC Embedded Controller класса JACE и на серверной Station;
- профили ресурсов и проверку совместимости Artifact до активации;
- автономное исполнение станции без центрального Supervisor;
- Primary / Standby pair с репликацией Point/Signal и состояния FBD;
- разделение Station HA, Field Access HA, Network HA и Device/Process HA;
- lease/epoch, независимое свидетельство владения и физически эффективный fencing до takeover;
- запрет автоматического failback по умолчанию и операторское подтверждение после readiness checks;
- Ethernet Remote I/O и протокольные шлюзы как общий сетевой путь обеих станций; последовательный порт, доступный только одному узлу, не считается резервируемым.

Это архитектурные требования, не реализованные возможности текущего DEV346 PointStore. До подключения реальных Workers и реализации HA должны быть определены версионируемые контракты, replication consistency, failure semantics и аппаратно-программные acceptance tests. Supervisor остаётся вне локального синхронного control path.


## 9. Уточнение lifecycle: Faulted и локальное восстановление

DEV346 добавляет локальную модель отказа:
- `fault()` переводит только работающий Runtime из Running в Faulted;
- Faulted немедленно отклоняет новые публикации PointValue;
- подготовка следующего поколения разрешена из Stopped или Faulted, но Generation обязано строго увеличиться;
- при подготовке нового поколения старые PointValue очищаются;
- повторный запуск того же поколения после Faulted запрещён.

Это локальный lifecycle guard. Он **не** доказывает остановку OS-процесса, не выполняет Supervisor recovery, не выдаёт HA Lease, не выполняет Fencing и не разрешает takeover физического управления. Эти действия остаются за отдельными архитектурными компонентами и контрактами.


## 10. Bounded Point/Signal telemetry ingress — реализованный локальный инкремент

В rust/avic-system-runtime/src/station_ingress.rs добавлен отдельный ограниченный ingress только для телеметрических PointValue:
- предел одновременно ожидающих элементов (max_items);
- независимый предел учтённого размера payload (max_bytes);
- reject-newest при переполнении: ранее принятые значения не вытесняются;
- отдельные счётчики accepted, dequeued, rejected_full, rejected_oversize, rejected_publish и текущей глубины/байтов;
- FIFO dequeue и возврат ёмкости после подтверждённой публикации;
- single-owner API через &mut self, без глобальной блокировки;
- фактическая проверка размера сериализованного value и идентификаторов до постановки в очередь.

`publish_next()` передаёт head в `StationRuntime::publish_point()` и удаляет его только после успешной публикации. При RuntimeNotRunning, stale Generation/Sequence, schema или другой ошибке элемент остаётся в очереди; счётчик rejected_publish увеличивается. `peek()` позволяет осмотреть head, а `discard_front()` — явно удалить его после отдельной обработки. Таким образом, некорректное сообщение не теряется молча, но без quarantine/dead-letter политики может блокировать FIFO очередь до решения владельца. Generation/schema/sequence validation остаются authoritative на стороне StationRuntime. Команды, OWN, lease, interlocks и события управления не имеют входа в этот telemetry queue и должны получить отдельный non-lossy contract.

max_bytes — консервативный учёт размера envelope (payload + идентификаторы + фиксированный overhead), а не измерение аллокаций allocator/RSS. Реальный межпроцессный transport, многопроизводительный lock-free ingress, fairness между Worker, per-source quotas и end-to-end backpressure пока не реализованы. Защита конфигурации ограничивает max_items значением 65 536, а max_bytes — 64 MiB; это верхние safety ceilings, не рекомендуемые production defaults.

Политика переполнения намеренно не использует drop-oldest/coalesce: пока нет утверждённой семантики point class, такая оптимизация могла бы скрыть переходы качества, аварийные изменения или sequence gaps. До появления классификации и явного loss contract применяется reject-newest с observability.


## 11. Worker Data Plane v1.0 — framing foundation

Реализован только framing/validation слой C Worker ↔ Rust Station Runtime. Подробный контракт: docs/architecture/WORKER_DATA_PLANE_V1_RU.md.

- Отдельный protocol от Host Control и Station Protocol.
- 108-byte fixed big-endian header, magic/version/kind/flags/payload length/worker ID/generation/sequence/correlation ID.
- Max frame payload 1 MiB; проверка длины и identity выполняется до обработки payload.
- Message kinds: HELLO, READY, TELEMETRY_BATCH, HEARTBEAT, ACK, NACK.
- Fail-closed на unknown major/minor/kind/flags, invalid header, payload size, worker identity, generation, sequence и message shape.
- C header rust/avic-system-runtime/include/avic_worker_data_v1.h и Rust parser worker_contract.rs.

Это не готовый IPC transport: payload codec, OS identity/ACL binding, session generation issuance, replay/gap state, backpressure и integration acceptance ещё отсутствуют. Production C Workers не подключать.
