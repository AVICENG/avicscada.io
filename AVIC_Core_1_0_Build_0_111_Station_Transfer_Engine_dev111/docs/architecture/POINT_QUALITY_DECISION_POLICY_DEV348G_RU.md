# DEV348G — Point Quality Decision Policy

Дата: 01.12.2026  
Статус: Draft implementation foundation  
База: DEV348F / PR #92

## 1. Назначение

DEV348G добавляет чистую policy-функцию, связывающую:
1. WorkerSampleV2 source quality и timestamp quality;
2. Point Class, разрешённый только через immutable Manifest Point Class Registry;
3. freshness evidence, вычисленный по монотонным часам Station Runtime;
4. EffectiveQuality и один фиксированный QualityReason.

Функция не изменяет CanonicalPointValueV2, не сохраняет переходы и не создаёт таймеры. Она возвращает детерминированное решение, которое позднее должен атомарно применить единственный владелец Point Runtime.

## 2. Источники полномочий

- Worker передаёт только исходные измерения, source quality/status/timestamp и sequence.
- Worker не передаёт Point Class, class version, sampling policy или EffectiveQuality.
- Point Class выбирается по point_id + authenticated source_id из активного Manifest Registry.
- Registry Generation обязана совпасть с sample Generation.
- Freshness вычисляется Rust policy evaluator по Station Runtime monotonic ticks.
- Supervisor не вычисляет point quality; его heartbeat/process lifecycle остаётся отдельным контуром.

## 3. Явная таблица приоритетов

| Приоритет | Условие | EffectiveQuality | QualityReason |
|---|---|---|---|
| 1 | Freshness EXPIRED, lease basis | COMM_LOST | SubscriptionLeaseExpired |
| 1 | Freshness EXPIRED, иной допустимый basis | COMM_LOST | FreshnessExpired |
| 2 | SourceQuality = BAD | BAD | SourceBad |
| 3 | SourceQuality = UNCERTAIN | UNCERTAIN | SourceUncertain |
| 4 | SourceQuality = UNKNOWN | UNCERTAIN | SourceStatusUnknown |
| 5 | Source timestamp INVALID или UNTRUSTED | UNCERTAIN | SourceTimestampInvalid |
| 6 | Freshness = AT_RISK | UNCERTAIN | FreshnessAtRisk |
| 7 | Source GOOD, timestamp VALID/MISSING, freshness FRESH/NOT_APPLICABLE | GOOD | None |

Expired freshness имеет приоритет над сохранённым последним source quality: текущая связь/подписка уже не подтверждена. Само последнее SourceQuality остаётся в WorkerSample/Canonical value как диагностическое исходное поле, но не превращается в текущее EffectiveQuality.

Source BAD имеет приоритет над AT_RISK: известная ошибка измерения не маскируется предупреждением о nearing deadline.

SourceQuality UNKNOWN никогда не повышается до GOOD; пока нет protocol-specific mapping, консервативный результат — UNCERTAIN.

Отсутствующий timestamp (Missing) сам по себе не означает плохое измерение: некоторые протоколы/устройства не дают source timestamp. INVALID/UNTRUSTED timestamp не позволяет выдать GOOD.

## 4. Freshness invariants

- NOT_APPLICABLE должен иметь basis NONE.
- FRESH / AT_RISK / EXPIRED обязаны иметь конкретный basis.
- Expired subscription lease → COMM_LOST / SubscriptionLeaseExpired.
- Другой expired freshness basis → COMM_LOST / FreshnessExpired.
- At-risk сам по себе → UNCERTAIN / FreshnessAtRisk, но не CommLost.
- On-change без reaffirmation и idle OnDemand возвращают NOT_APPLICABLE и не создают ложный CommLost.

## 5. Реализация DEV348G

Добавлен point_quality_policy.rs:
- decide_effective_quality — чистая decision table с проверкой state/basis consistency;
- evaluate_sample_quality — разрешает точный Point Class из Registry, проверяет sample/Generation, запускает freshness evaluator и возвращает decision;
- результат содержит point/source/generation/sequence/class identity и freshness snapshot;
- enum QualityReason расширен отдельной причиной FreshnessAtRisk.

Unit tests проверяют каждую ветку таблицы, приоритеты, invalid/untrusted timestamp, missing timestamp, несовместимую пару state/basis, Manifest class resolution и Generation fencing.

## 6. Ограничения

Не реализованы:
- атомарная сборка/публикация CanonicalPointValueV2;
- stateful Quality Transition Engine и last-valid-value retention;
- source timestamp age/future/precision policy against trusted UTC clock;
- protocol-specific status mapping для BACnet/Modbus/SNMP/etc.;
- point sequence gap/loss accounting и native source sequence policy;
- bounded diagnostics/events, persistence/WAL/replay;
- runtime scheduler, alarms, UI, command/OWN interlock integration;
- production driver admission и hardware acceptance.

Это pure policy decision foundation, не полный production Quality Engine.
