# DEV348E — Point Class validation and monotonic Freshness Evaluator

Дата: 01.12.2026  
Статус: Draft implementation foundation  
База: DEV348D / PR #90

## 1. Назначение и границы

DEV348E добавляет чистую, детерминированную функцию валидации Point Class и вычисления freshness по монотонным временным отметкам.

Владелец production policy — только Rust Station Runtime. HTML/JavaScript Workbench передаёт изменения descriptor в Rust Engineering Core; только Rust Core валидирует descriptor и включает его в подписанный Station Manifest. C Worker передаёт source samples и protocol/session evidence, но не назначает Point Class и не вычисляет EffectiveQuality. Rust Supervisor продолжает владеть только process lifecycle/watchdog.

Этот increment не:
- меняет текущий PointValue v1 publish path;
- не активирует PointValue v2 в production;
- не запускает таймерный scheduler/background thread;
- не изменяет EffectiveQuality и не генерирует CommLost;
- не реализует Manifest loader, Point Class registry, persistence, WAL или HA.

## 2. PointClassDescriptor

Rust module `point_freshness.rs` вводит:
- stable `class_id` и `class_version`;
- `SequenceSemantics`: `MonotonicOnly` или `ContiguousExpected`;
- один из пяти delivery policies;
- fail-closed validation идентификатора, версии, cadence, missed intervals, retry/jitter budget, arithmetic overflow и sequence guarantees.

Point Class — семантика доставки/свежести, не тип значения, единица измерения, протокол или устройство.

### 2.1 PERIODIC

Обязательны expected interval, jitter, missed intervals, retry budget и at-risk window.

Deadline budget:

`expected_interval × missed_intervals + allowed_jitter + max_retry_budget`

Freshness отсчитывается от последнего принятого sample receive tick. Нет первого sample — состояние `NOT_APPLICABLE`, а не автоматически CommLost.

`ContiguousExpected` разрешён только при явном `emits_every_interval = true`. Если Worker suppresses unchanged values, Point sequence должен оставаться `MonotonicOnly`.

### 2.2 ON_CHANGE

- `refresh = None`: отсутствие изменений не создаёт freshness expiry; evaluator всегда возвращает `NOT_APPLICABLE`.
- `PeriodicReaffirmation`: отдельное подтверждение канала может обновить freshness evidence, но не переписывает value и source timestamp.
- Используется наиболее поздний из valid sample receive tick и valid reaffirmation tick.
- `ContiguousExpected` запрещён: пропуск номеров не доказывает потерю on-change sample.

### 2.3 EVENT_DRIVEN

- Silence между событиями не означает stale.
- Если Point Class не задаёт subscription lease, freshness остаётся `NOT_APPLICABLE`.
- Если lease задан, session/protocol owner передаёт абсолютный expiry tick на монотонной шкале Station Runtime.
- Evaluator вычисляет `FRESH / AT_RISK / EXPIRED` только по lease expiry, а не по отсутствию событий.
- `ContiguousExpected` запрещён.

### 2.4 ON_DEMAND

- Idle point не становится stale/CommLost от времени.
- Request timeout и retry budget валидируются отдельно, но active request lifecycle здесь не реализован.
- Evaluator возвращает `NOT_APPLICABLE` для idle freshness.
- Correlation ID, timeout и late response fencing остаются отдельной request-engine задачей.
- `ContiguousExpected` запрещён.

### 2.5 AGGREGATED

- Обязательны aggregation window, expected publish interval, jitter, missed intervals, retry budget, partial-window policy.
- Deadline budget:

`aggregation_window + expected_publish_interval × missed_intervals + allowed_jitter + max_retry_budget`

- `ContiguousExpected` разрешён только при явном `emits_every_window = true`.
- `PartialWindowPolicy` сейчас только часть descriptor; обработка partial window и Quality mapping не исполняются.

## 3. Monotonic evaluation

`evaluate_point_freshness(class, observation, now_monotonic_ns)` — чистая функция:
- проверяет descriptor;
- использует только монотонные ticks для freshness deadlines;
- проверяет clock regression;
- вычисляет deadline через checked arithmetic;
- возвращает `FreshnessEvaluation`: state, basis, age, remaining budget, absolute deadline tick.

Для PERIODIC/AGGREGATED deadline привязан к last sample. Для ON_CHANGE с reaffirmation — к последнему sample или reaffirmation. Для EVENT_DRIVEN — к protocol-provided subscription lease expiry.

Evaluator не принимает source timestamp в качестве monotonic clock и не выводит физический возраст измерения из receive time. Source timestamp validation/age остаются отдельным доменом.

Monotonic tick нельзя переносить между процессами или узлами как абсолютное время. После рестарта нужен отдельный checkpoint/rebase contract; он не входит в DEV348E.

## 4. At-risk и overflow

- `at_risk_window` должен быть строго меньше вычисленного timeout/lease.
- Нулевые cadence/lease/request timeout и нулевое число missed intervals отвергаются.
- Deadline multiplication/addition выполняется checked arithmetic; overflow fail-closed.
- No universal defaults are introduced; descriptor values are explicit and versioned.
- Нет неограниченного списка событий или динамического таймерного накопления.

## 5. Acceptance coverage

Unit tests включают:
- PERIODIC Fresh → AtRisk → Expired;
- отсутствие первого sample;
- ON_CHANGE без reaffirmation и с reaffirmation;
- EVENT_DRIVEN healthy subscription без событий и lease expiry;
- ON_DEMAND idle;
- AGGREGATED deadline с aggregation window;
- запрет contiguous sequence без emission guarantee;
- zero cadence/missed intervals;
- overflow;
- monotonic clock regression;
- invalid class identity/version.

## 6. Следующие этапы

1. Утвердить DEV348B Point Class contract и DEV348C PointValue v2 contract.
2. Интегрировать descriptor registry в signed Station Manifest compiler/loader.
3. Добавить deterministic fake-clock integration в Rust Station Runtime.
4. Связать freshness result с PointValue v2 effective quality state machine (без mutation в Worker).
5. Добавить bounded transition diagnostics/event stream.
6. Добавить protocol/device-specific mapping and acceptance vectors для каждого Worker.
7. Только после этого включать freshness-driven CommLost и Command Engine quality validation.

## 7. Статус и non-claims

**Реализовано:** descriptor/policy types, fail-closed descriptor validation, deterministic monotonic freshness evaluation, unit tests.

**Не реализовано:** Point Class registry, Manifest integration, runtime scheduling, active OnDemand request engine, partial aggregate processing, source timestamp age, EffectiveQuality transitions, durable recovery, alarms/UI, driver hardware acceptance.

DEV348E — foundation only, не production Freshness Engine.
