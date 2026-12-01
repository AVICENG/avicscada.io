# DEV348I — Confirmed Point Sequence Gap and Quality Policy

Дата: 01.12.2026  
Статус: Draft implementation foundation  
База: DEV348H / PR #94

## 1. Назначение

DEV348I связывает подтверждённый Point Sequence gap с EffectiveQuality decision. Он не меняет три независимые последовательности AVIC:
- Worker IPC frame sequence;
- Point sequence;
- native protocol/device source sequence.

Только Point Sequence Tracker может подтвердить point-sample loss. Numeric gap при MonotonicOnly не считается потерей.

## 2. Правило качества

В Quality policy добавлен вход confirmed_sequence_loss:
- false для первого sample;
- false для MonotonicOnly даже при числовом gap;
- true только для ContiguousExpected при gap после первого accepted sample.

Приоритеты:
1. Freshness EXPIRED → COMM_LOST.
2. Source BAD → BAD.
3. Source UNCERTAIN/UNKNOWN → UNCERTAIN.
4. Invalid/untrusted source timestamp → UNCERTAIN.
5. Confirmed ContiguousExpected sequence gap → UNCERTAIN / PointSequenceGap.
6. Freshness AT_RISK → UNCERTAIN / FreshnessAtRisk.
7. Иначе допустим GOOD.

Таким образом, потеря одного или нескольких samples не создаёт COMM_LOST автоматически. Последний принятый sample остаётся доступен, но quality decision отмечает потерю данных. Протокольный статус и source quality остаются отдельными диагностическими полями.

## 3. Порядок выполнения

evaluate_sample_quality_with_sequence:
1. Проверяет WorkerSample и Generation через Registry.
2. Разрешает immutable Point Class из Manifest.
3. Вычисляет Freshness по monotonic clock.
4. Передвигает Point Sequence cursor только после успешных шагов 1–3.
5. Применяет quality decision с confirmed_loss.
6. Возвращает snapshot; не мутирует CanonicalPointValueV2.

Повтор/sequence regression отвергается до изменения cursor. Подтверждённый gap принимает текущий корректный sample и продвигает cursor, чтобы следующий ожидаемый номер мог быть обработан нормально.

## 4. Реализация DEV348I

- Добавлен QualityReason::PointSequenceGap.
- Добавлена decide_effective_quality_with_sequence.
- Добавлена evaluate_sample_quality_with_sequence, использующая Registry, Freshness Evaluator и Generation-scoped Point Sequence Tracker.
- MonotonicOnly gap не ухудшает качество.
- ContiguousExpected gap ухудшает GOOD до UNCERTAIN / PointSequenceGap, но не до COMM_LOST.
- Source BAD и Expired freshness сохраняют более высокий приоритет.
- Добавлены integration-style unit tests для обеих sequence semantics.

## 5. Ограничения

Не реализованы stateful quality transition persistence, last-valid-value policy, retransmission/replay, gap recovery/acknowledgment, native source sequence mapping, protocol-specific loss evidence, alarm/event delivery, diagnostics retention, durable cursor checkpoint, failover transfer или production ingress integration.

DEV348I — pure policy integration, не полный production Loss/Quality Engine.
