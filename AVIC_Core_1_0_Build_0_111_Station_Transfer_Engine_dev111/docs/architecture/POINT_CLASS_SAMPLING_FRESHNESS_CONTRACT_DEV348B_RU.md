# DEV348B — Point Class, Sampling и Freshness Contract

Дата: 01.12.2026  
Статус: Draft architecture contract; требуется review до production implementation  
База: DEV348A / PR #87

## 1. Назначение

Определить нормативную модель Point Class и доставки измерений, без которой нельзя корректно трактовать разрывы Point sequence, вычислять freshness и автоматически менять effective Quality.

Point Class описывает **как измерение должно поступать и стареть**, а не тип данных, единицу измерения, оборудование или протокол. Тип значения (Boolean/Float/Enum/String), engineering units, semantic tag и delivery policy — отдельные измерения конфигурации точки.

Этот документ не задаёт универсальные временные defaults и не объявляет Quality/Freshness Engine реализованным.

## 2. Единственные владельцы

- **Python AVIC Core / Workbench:** инженер задаёт Point Class и параметры; валидирует конфигурацию; компилирует неизменяемую конфигурацию в Station Manifest / deployment artifact. Python не вычисляет production freshness.
- **Rust Station Runtime:** единственный владелец Point/Signal state, point sequence acceptance, sampling policy execution, freshness deadlines и effective Quality.
- **C Worker:** выполняет protocol acquisition, source-status decoding и выдаёт samples с явно заданной delivery semantics. Worker не назначает инженерные freshness deadlines и не управляет effective Quality.
- **Rust Supervisor:** владелец process heartbeat/watchdog и lifecycle Worker. Отсутствие telemetry не даёт Supervisor права самостоятельно менять Point Quality или выполнять restart без process watchdog evidence.
- **Command Engine / OWN:** в будущем проверяет effective Quality и freshness как часть command validation; не получает bypass из Point Class.

## 3. Модель конфигурации Point

Каждая production точка должна ссылаться на immutable, versioned Point Class descriptor:

- class_id — namespaced stable ID;
- class_version — immutable semantic version;
- delivery_mode — одно из значений раздела 4;
- sequence_semantics — monotonic_only или contiguous_expected;
- параметры cadence / refresh / timeout, обязательные для выбранного режима;
- timestamp policy;
- source communication-loss policy;
- явные limits для retry, jitter, deadband и burst, когда применимо.

Point configuration содержит ссылку на descriptor и только разрешённые overrides. Override не может отключить обязательную safety-проверку, расширить верхние лимиты Runtime или превратить неизвестную доставку в GOOD.

Descriptor и overrides входят в Station Manifest и его digest. Worker не может прислать или переопределить Point Class в telemetry payload.

## 4. Нормативные delivery modes

### 4.1 PERIODIC

Применяется, когда Worker обязан получать/публиковать sample с заданным cadence.

Обязательные параметры:
- expected_interval — ожидаемый интервал успешного sample;
- allowed_jitter — допустимое отклонение;
- missed_intervals — сколько ожидаемых интервалов допускается пропустить до freshness expiry;
- max_retry_budget — верхняя граница времени retry, учитываемая при вычислении deadline;
- sequence_semantics = contiguous_expected, только если Worker гарантирует увеличение Point sequence на каждый ожидаемый sample.

Deadline вычисляется из утверждённых параметров и не может быть меньше ожидаемого cadence + разрешённого jitter + retry budget. Конкретное значение валидируется при компиляции и повторно при загрузке Manifest. Никакого глобального значения для всех точек.

### 4.2 ON_CHANGE

Применяется, когда sample публикуется при изменении значения/состояния согласно deadband или change criteria.

Обязательные параметры:
- явное change criterion (exact, numeric deadband, enum transition и т. п.);
- максимальная частота публикации / burst limit;
- refresh_mode: none или periodic_reaffirmation.

Если refresh_mode = none, отсутствие новых samples само по себе **не означает stale или CommLost**. Для freshness может использоваться только отдельное подтверждение канала/подписки, определённое протоколом; оно не должно выдаваться за новое измерение.

Если включена periodic reaffirmation, обязательны refresh_interval, jitter и timeout. Reaffirmation подтверждает актуальность источника только в пределах гарантий протокола и не меняет source timestamp.

Point sequence при обычном on-change режиме имеет monotonic_only; разрыв номеров не является доказательством потери sample.

### 4.3 EVENT_DRIVEN

Применяется к событиям, alarm/event notifications и асинхронным источникам.

Обязательны:
- тип/контракт подписки или event source;
- правила идентификации и дедупликации события;
- подтверждение состояния подписки/lease, если протокол это предоставляет;
- отдельная политика event retention/backpressure.

Нет freshness timeout только из-за отсутствия событий. CommLost допускается по подтверждённому source/session failure или истечению настроенного subscription lease. Событие не может быть отброшено или coalesced без отдельной семантики класса.

### 4.4 ON_DEMAND

Применяется к точкам, читаемым только по запросу.

- В отсутствие запроса точка не становится CommLost только потому, что давно не опрашивалась.
- Для активного запроса задаются deadline и retry budget.
- Результат связывается с correlation/request ID; late response не должен перезаписать более новый результат.
- Если инженер задаёт максимальный возраст последнего результата для отображения/использования, он задаётся явно и отделяется от source communication state.

### 4.5 AGGREGATED

Применяется к пакетным/агрегированным данным, где одно значение описывает временное окно или batch.

Обязательны:
- интервал/окно агрегации;
- timestamp семантика (sample time, window start/end, publish time);
- ожидаемая cadence публикации;
- правила частичных/неполных окон;
- sequence semantics для агрегата.

Freshness оценивается по контракту агрегата и timestamp семантике, а не по cadence отдельных исходных сигналов.

## 5. Разделение sequence domains

1. **Worker frame sequence** — один номер на TELEMETRY_BATCH в рамках Worker Generation. Выявляет пропуски транспортных кадров.
2. **Point publication sequence** — отдельный монотонный номер конкретной точки в рамках Worker Generation. Его правила задаёт Point Class.
3. **Native source sequence** — протокольный sequence/transaction/event counter, если он существует. При необходимости хранится отдельно и никогда не подменяет Worker frame sequence или Point publication sequence.

Правила:
- contiguous_expected разрешён только когда контракт доставки гарантирует каждый номер; gap создаёт point-level loss diagnostic.
- monotonic_only означает, что sequence должен возрастать, но пропуск номера не доказывает потерю.
- Для ON_CHANGE без reaffirmation, EVENT_DRIVEN и ON_DEMAND по умолчанию используется monotonic_only.
- Для PERIODIC contiguous_expected применяется только если Worker действительно увеличивает sequence на каждый ожидаемый период, включая отсутствие изменения значения.
- Frame gap никогда автоматически не превращается в Point gap: без списка точек в пропущенном frame неизвестно, какие точки затронуты.

## 6. Clock и timestamp contract

- Runtime freshness deadlines измеряются монотонными часами Station Runtime, не системным wall clock, чтобы NTP/ручная коррекция времени не ускоряли и не откладывали timeout.
- Source timestamp сохраняется только если он действительно предоставлен источником и прошёл protocol validation. Отсутствующий timestamp остаётся отсутствующим.
- Receive wall-clock timestamp — время получения AVIC; оно не выдаётся за source timestamp.
- При отсутствии source timestamp PERIODIC freshness может опираться на факт успешного poll/receive только если Point Class явно выбирает receive_time как freshness basis. Это подтверждает cadence доставки, но не возраст физического измерения.
- Source timestamp age и receive inactivity — разные измерения и разные причины деградации.
- Для перезапуска/HA перенос монотонных дедлайнов между процессами/узлами требует отдельного checkpoint/rebase contract; нельзя переносить значения monotonic clock между хостами как абсолютное время.

## 7. Source Quality и Effective Quality

Текущий PointValue v1 содержит одно поле quality (Good/Uncertain/Bad/CommLost), поэтому оно не позволяет во всех случаях восстановить, что сообщил источник, а что вычислил Runtime. Нельзя считать v1 quality исключительно source quality. До schema v2:

- v1 quality сохраняется как legacy combined quality с provenance, если она известна; неизвестное происхождение не угадывается;
- COMM_LOST в v1 допускается только при явно подтверждённой adapter/device communication failure, но не как вывод из тишины, frame gap или общего freshness timeout;
- Runtime не должен молча переопределять v1 quality freshness timeout-ом;
- полная автоматическая freshness-to-quality обработка не включается в production.

Для следующей версии PointValue требуется явное разделение (подробный контракт — DEV348C):
- source_quality — canonical quality, полученное из документированного статуса измерения (Good/Uncertain/Bad/Unknown); CommLost не является качеством измерения и не входит в этот домен;
- effective_quality — результат применения Runtime freshness / communication policy (Good/Uncertain/Bad/CommLost);
- quality_reason — стабильный diagnostic reason code;
- quality_since / transition metadata — время изменения состояния;
- freshness basis / last-valid-sample metadata, если требуется для диагностики и восстановления.

Эти поля не добавляются ad hoc в v1; schema major/version и backward compatibility должны быть утверждены отдельно. v1 migration is not always lossless: ambiguous legacy quality must retain explicit legacy provenance and must not be reverse-engineered into source/effective values.

### Effective Quality rules (target contract)

- GOOD допускается только если source quality = Good, точка привязана к действующему источнику, и применимые freshness checks пройдены.
- UNCERTAIN и BAD из source mapping сохраняются как отдельное source состояние; неизвестный protocol status не преобразуется в GOOD.
- CommLost появляется только при подтверждённой потере связи или expiry явно настроенного freshness/lease deadline; в PointValue v2 это Runtime-derived effective state, а не source_quality.
- Если одновременно есть source Bad и CommLost, effective state может отражать CommLost, но исходный source_quality и причина Bad должны сохраняться отдельно.
- Reconnect или Worker READY не восстанавливает GOOD. Для восстановления нужен новый валидный sample, а для periodic/on-change reaffirmation — только если class contract явно разрешает подтверждение без изменения измерения.
- Старое значение может оставаться доступным как last-known snapshot, но UI/FBD/Command validation обязаны видеть его effective Quality и age; нельзя показывать его как свежее.

## 8. Communication state не равен Point Quality

Раздельно отслеживаются:
- Worker process state (Supervisor watchdog);
- Worker Data Plane session/transport state;
- device/channel communication state (protocol driver);
- per-point freshness/effective Quality.

Один frame gap, ACK/NACK, reconnect или READY не является универсальным доказательством исправности/неисправности всех устройств и точек Worker.

Для multi-device Worker потеря одного downstream device/channel затрагивает только точки, привязанные к этому device/channel, а не весь Worker.

## 9. Backpressure, loss и recovery

- Очереди остаются bounded и per-Worker; при overflow действует явный NACK/reject, без drop-oldest и без скрытого coalescing.
- Coalescing допустим только для Point Class, который явно объявляет idempotent latest-value semantics и сохраняет диагностику отброшенного диапазона; никогда для alarms/events/commands.
- Повтор telemetry frame использует только существующую exact-retry семантику; frame sequence commit происходит после admission.
- Quarantine permanent Point Runtime rejection не должна автоматически менять Quality и остаётся отдельной от durable event journal.
- При Generation change старые frame/session данные fenced; Point sequence начинает новый generation domain согласно Manifest contract.
- После рестарта качество не восстанавливается из одного process heartbeat. Durable sample/quality recovery требует DEV349 journal/checkpoint design и отдельного acceptance.

## 10. Acceptance vectors для каждого Point Class и Worker

| Class | Сценарий | Ожидаемое поведение |
|---|---|---|
| PERIODIC | sample в cadence | принять, обновить receive state |
| PERIODIC | превышен deadline | freshness expired по policy; не подменять source timestamp |
| PERIODIC | retry в пределах budget | не объявлять CommLost до конца утверждённого deadline |
| PERIODIC | point sequence gap, contiguous_expected | point-level loss diagnostic |
| ON_CHANGE | значение не менялось, refresh_mode=none | отсутствие sample не означает stale |
| ON_CHANGE | periodic reaffirmation | подтверждать только в пределах гарантий протокола |
| ON_CHANGE | numeric deadband | не публиковать ложные transitions; bounded rate |
| EVENT_DRIVEN | нет событий, subscription healthy | не объявлять stale |
| EVENT_DRIVEN | subscription lease expired | channel/subscription loss diagnostic |
| ON_DEMAND | нет активного запроса | idle не означает CommLost |
| ON_DEMAND | request timeout | ошибка конкретного запроса; не перезаписывать новым GOOD |
| AGGREGATED | неполное окно | применить явно заданную partial-window policy |
| ALL | reconnect без sample | не восстанавливать GOOD |
| ALL | unknown source status | fail-closed; никогда не GOOD |
| ALL | Worker frame gap | только Worker-level diagnostic, без массового point quality mutation |
| ALL | Runtime restart | no durable claims until journal/checkpoint acceptance |

## 11. Compile-time / load-time validation

Manifest compiler и Rust Runtime loader обязаны отвергать:
- отсутствующий/неизвестный Point Class ID или несовместимую версию;
- PERIODIC без interval/deadline inputs;
- ON_CHANGE с freshness timeout без reaffirmation/lease semantics;
- EVENT_DRIVEN без event/subscription contract;
- ON_DEMAND с глобальным idle timeout, трактуемым как CommLost;
- contiguous_expected без доказуемой гарантии sequence emission;
- отрицательные/нулевые/переполненные интервалы, overflow при вычислении deadline и превышение runtime ceilings;
- несовместимые overrides и неподдерживаемые timestamp policies.

Unknown class/version — fail closed; нельзя выбирать default class автоматически.

## 12. Этапы реализации

1. Утвердить этот Point Class contract и протокольные mapping tables для каждого Worker.
2. Спроектировать versioned PointValue v2 (source_quality / effective_quality / reason metadata) и совместимость.
3. Реализовать Rust Station Runtime policy evaluator и bounded deadline scheduler с монотонными часами.
4. Реализовать per-class acceptance tests и deterministic clock tests.
5. Добавить Manifest compiler/loader validation.
6. Провести driver-by-driver acceptance на Linux/Windows и реальном оборудовании.
7. Только затем разрешать production quality/freshness claims.

## 13. Не реализовано

Этот документ — проект контракта, не код:
- Point Class registry/compiler;
- PointValue v2;
- effective Quality/Freshness Engine;
- monotonic deadline scheduler;
- protocol-specific BACnet/Modbus/MQTT/OPC UA/SNMP mappings;
- operator alarms/metrics/UI;
- durable WAL/checkpoint/replay;
- production driver admission и hardware acceptance.

**Статус:** Draft. Не включать freshness-driven CommLost в production до утверждения Point Class, PointValue v2 и соответствующих тестов.
