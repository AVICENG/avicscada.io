# DEV347 — Worker Ingress Quarantine и permanent rejection policy

Дата: 01.12.2026  
Ветка: `runtime/worker-ingress-quarantine-dev347`  
Статус: implementation committed; exact-head CI pending

## 1. Архитектурная сверка до изменения

Нормативные источники:
- `ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`: Point/Signal Runtime, Worker Data Plane, generation/sequence fencing и разделение control/data plane.
- `ARCHITECTURE_CHANGE_GATE_RU.md`: обязательная проверка до и после изменения.

Изменяемый компонент — только telemetry ingress внутри Rust Station Runtime. Host Control, Rust Supervisor, OS process lifecycle, Worker frame contract, Station Protocol и Command Engine / OWN не меняются.

## 2. Проблема

До DEV347 любая ошибка `StationRuntime::publish_point` оставляла head sample в Worker lane. Это было безопасно в отношении потери данных, но постоянная ошибка (например, stale generation или stale per-point sequence) могла бесконечно занимать head и не позволять последующим корректным samples этого Worker достигать Point Runtime.

Round-robin уже защищал остальные Worker lanes, но не восстанавливал прогресс внутри повреждённой lane.

## 3. Классификация ошибок

| Ошибка | Поведение |
|---|---|
| `RuntimeNotRunning` | Временная: сохранить head в исходной lane и повторить после восстановления Runtime |
| `InvalidPointId` | Постоянная: quarantine |
| `InvalidSourceId` | Постоянная: quarantine |
| `UnsupportedSchemaVersion` | Постоянная: quarantine |
| `StaleGeneration` | Постоянная: quarantine |
| `StaleSequence` | Постоянная: quarantine |

Классификация реализована exhaustive `match`: `RuntimeNotRunning` — transient; все пять известных contract rejection — permanent quarantine candidates. Добавление нового варианта `PointPublishError` теперь вызывает compile error до явного выбора retry/quarantine policy.

## 4. Bounded quarantine

- Только отдельная in-memory очередь для отклонённых telemetry samples.
- Лимит: 1 024 записи и 64 MiB учтённого размера.
- Сохраняются Worker ID, исходный WorkerPoint и точная причина отказа.
- `take_quarantined()` передаёт oldest entry вызывающему коду; запись удаляется из quarantine только при явном вызове API.
- Если quarantine достигла лимита, исходный sample не удаляется и остаётся в head исходной lane; возвращается `QuarantineFull`.
- Счётчики показывают quarantined и quarantine_blocked по Worker, а aggregate stats — размер quarantine.

Quarantine не является durable storage. Она не переживает процесс Host/Runtime и не заменяет WAL, audit journal, dead-letter persistence или recovery. До их реализации production guarantee сохранности quarantined data отсутствует.

## 5. Поведение качества и sequence loss

DEV347 не меняет Quality автоматически. Sequence gap на уровне Worker frame или Point sample не позволяет достоверно определить, какие именно точки/переходы были пропущены, если нет отдельного point-class и sampling contract.

Запрещено:
- синтезировать GOOD или подменять BAD/UNCERTAIN;
- генерировать source timestamp;
- считать ACK подтверждением публикации в поле или physical readback;
- повторно помещать постоянную ошибку в бесконечный retry loop;
- отправлять команды через telemetry ingress.

Quality mapping и loss semantics остаются отдельным контрактным этапом с правилами per-driver/per-point-class и явными acceptance vectors.

## 6. Проверки

Добавлены тесты:
1. Stale-generation sample перемещается в quarantine с сохранением Worker ID, PointValue и причины.
2. Quarantine не мешает другому Worker обслуживаться round-robin.
3. RuntimeNotRunning сохраняет head и не помещает его в quarantine.
4. При заполненной quarantine запись остаётся в исходной lane, возвращается QuarantineFull, счётчики отражают фактическое состояние.

Точный CI для DEV347 должен включать Rust Linux + Windows format/tests/Clippy и полный AVIC Core CI на exact HEAD.

## 7. Архитектурная сверка после изменения

- Один production Point/Signal owner — Rust Station Runtime.
- Supervisor не переносит telemetry и не исполняет point semantics.
- C Workers остаются protocol/data producers.
- Worker lanes и station budgets bounded; round-robin сохранён.
- Command Plane / OWN не затронут и не смешан с telemetry.
- Нет dual owner, Python production fallback или прямого Worker-to-device command path.

## 8. Не входит в DEV347

- Durable quarantine journal/WAL и replay после рестарта.
- Автоматический reconnect и durable ACK receipt.
- Нормативный quality mapping и per-point-class loss policy.
- Command Engine / OWN, физические команды и Readback.
- FBD scheduler/IR execution.
- Station Artifact activation, atomic hot reload и Site HA failover.
- Production C Worker migration и field hardware acceptance.

**Статус:** узкий reliability increment; не является production readiness Station Runtime или C Worker Data Plane.
