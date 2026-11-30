# DEV344 — FBD Semantic Contract: базовые правила и тестовые векторы

Дата: 2026-11-30  
Статус: normative draft для DEV344; до принятия в Rust Runtime должен пройти semantic review и machine validation.  
Область: 19 legacy block types из FBDService.BLOCKS. Это целевой контракт, а не утверждение, что блоки уже реализованы на Rust.

## 1. Общие правила контракта

### 1.1 Представление сигнала

Каждый runtime signal несёт как минимум:

- `value`: типизированное значение либо отсутствие значения;
- `quality`: `GOOD | UNCERTAIN | BAD | COMM_LOST`;
- `timestamp`: время получения/формирования значения в согласованной шкале;
- `provenance`: источник/цепочка происхождения, включая Station и Point identity;
- `unit`: размерность и единица измерения для числовых сигналов.

Нельзя заменять отсутствующее/недостоверное значение на 0, false или пустую строку. Нельзя молча преобразовывать BAD/COMM_LOST в GOOD.

### 1.2 Базовая политика качества

Для вычислительных блоков по умолчанию действует fail-closed политика:

1. Все обязательные входы должны быть подключены либо иметь явно заданный и типизированный descriptor default.
2. Если хотя бы один обязательный вход не GOOD, блок не исполняет алгоритм и выдаёт соответствующее не-GOOD качество; значение результата отсутствует, кроме отдельно оговорённого stateful hold behavior.
3. При нескольких не-GOOD входах итоговое качество выбирается детерминированно по фиксированному приоритету: COMM_LOST, BAD, UNCERTAIN. Список причин сохраняется в diagnostics; приоритет не означает, что причины теряются.
4. GOOD разрешено только при валидных входах и успешном вычислении.
5. Невалидный параметр, несовместимая единица, деление на ноль, non-finite результат или runtime fault дают BAD + typed diagnostic, а не необработанное исключение.
6. Временная метка результата и provenance формируются детерминированно из входов и политики блока. Для derived values сохраняются contributing input references.

Это базовая политика для арифметики, логики, сравнения и ограничителей. Блоки выбора и stateful блоки имеют дополнительные правила ниже.

### 1.3 Типы, единицы и числовая безопасность

- Boolean не приводится к числу и наоборот.
- Числовые порты обязаны объявлять dimension/unit. Совместимые единицы могут быть преобразованы только явным, детерминированным conversion step в IR; неявное преобразование запрещено.
- Для ADD/SUB и сравнений размерности входов должны совпадать после явного conversion.
- MUL/DIV вычисляют результирующую размерность по алгебре единиц.
- NaN и ±Inf запрещены на границе production signal и после каждого арифметического блока.
- Overflow, underflow согласно выбранной numeric representation, divide-by-zero и domain errors дают BAD с отдельным diagnostic code.
- Сравнения строгие; epsilon/tolerance не применяется без отдельного параметра/версии семантики.

### 1.4 Планирование и состояние

- Комбинаторные графы компилируются в deterministic topological schedule; циклы запрещены, если отдельный feedback/delay component не определяет временную семантику.
- Stateful block state принадлежит Rust Station Runtime, идентифицируется стабильным component instance ID и versioned state schema.
- Состояние фиксируется атомарно только после успешного завершения цикла/транзакции соответствующего графа.
- При BAD/UNCERTAIN/COMM_LOST stateful блок не изменяет внутреннее состояние; выходное значение может удерживать последнее подтверждённое состояние только если это прямо определено блоком, при этом quality остаётся не-GOOD.
- Перезапуск и обновление пакета не должны сбрасывать или мигрировать state молча: требуется совместимая schema либо подписанная явная migration.

### 1.5 Физические выходы

BOOL_OUTPUT и FLOAT_OUTPUT — логические sink-компоненты. Они не являются разрешением на запись в устройство. Физическая команда должна отдельно пройти command ownership, permission, interlock, fencing, freshness/deadline и output policy Rust Station Runtime.

## 2. Канонические тест-векторы

Векторы ниже задают минимальные позитивные и негативные проверки. В машинном наборе значения должны сериализоваться без потери точности; для float comparison применяется exact representation либо явно заданная tolerance в конкретном vector.

| Type ID (legacy alias) | Контракт портов / единиц | Вектор GOOD | Негативный / граничный вектор | Ожидаемый результат |
|---|---|---|---|---|
| `com.avic.input.boolean` (BOOL_INPUT) | OUT: bool; только simulation/test override, не production field source | override=true, quality=GOOD → true | override отсутствует в production context → diagnostic INPUT_SOURCE_NOT_BOUND | GOOD только для разрешённого simulation source; иначе fail-closed |
| `com.avic.input.float` (FLOAT_INPUT) | OUT: finite numeric + declared unit; только simulation/test override | 21.5 °C → 21.5 °C | NaN / +Inf → BAD, NON_FINITE_INPUT | Не принимать non-finite |
| `com.avic.input.point` (POINT_INPUT) | OUT: resolved static type/unit; source Point reference обязателен | Point=23.5 °C, GOOD → 23.5 °C с timestamp/provenance | COMM_LOST или null value → соответствующее quality, value отсутствует | Не-GOOD не превращается в GOOD и не подменяется нулём |
| `com.avic.schedule.output` (SCHEDULE) | OUT: compile-time resolved BOOLEAN/NUMERIC/STRING/ENUM; unit для numeric | расписание активно: BOOLEAN true, GOOD | неизвестный тип/неразрешённое расписание → BAD, SCHEDULE_TYPE_UNRESOLVED / SCHEDULE_UNAVAILABLE | Только schedule intent; никакой прямой field write |
| `com.avic.logic.and` (AND) | A,B: bool → OUT bool | true AND false → false | A=GOOD, B=COMM_LOST → value отсутствует, COMM_LOST | Все обязательные входы GOOD |
| `com.avic.logic.or` (OR) | A,B: bool → OUT bool | false OR true → true | A=UNCERTAIN, B=GOOD → value отсутствует, UNCERTAIN | Не использовать short-circuit для сокрытия не-GOOD обязательного входа |
| `com.avic.logic.not` (NOT) | IN: bool → OUT bool | NOT false → true | IN=BAD → value отсутствует, BAD | Тип строго bool |
| `com.avic.math.add` (ADD) | A,B: numeric; одинаковая dimension после явного conversion | 20 °C + 2 Δ°C → 22 °C (только если типы абсолютной/разностной температуры корректно представлены) | m + s → BAD, UNIT_DIMENSION_MISMATCH | Сложение только совместимых размерностей; affine units требуют корректной unit algebra |
| `com.avic.math.subtract` (SUB) | A,B: numeric; совместимые units | 22 °C − 20 °C → 2 Δ°C | деление? нет; несовместимые размерности → BAD | Разность абсолютных температур выдаёт delta unit при корректной unit model |
| `com.avic.math.multiply` (MUL) | A,B: numeric; OUT unit = A.unit × B.unit | 2 m × 3 m → 6 m² | результат Inf/overflow → BAD, NUMERIC_OVERFLOW | Размерность вычисляется, не копируется произвольно |
| `com.avic.math.divide` (DIV) | A,B: numeric; OUT unit = A.unit / B.unit | 10 kPa / 2 → 5 kPa | B=0 → BAD, DIVIDE_BY_ZERO | Никаких NaN/Inf |
| `com.avic.logic.select` (SELECT) | SEL: bool; A,B: same resolved type/unit; OUT type/unit same | SEL=true, A=10, B=20 → 10 | SEL=COMM_LOST → no value, COMM_LOST; selected A non-GOOD → propagate its quality | Учитываются SEL и только выбранная ветвь; невыбранная ветвь не блокирует результат, но остаётся compile-time type checked |
| `com.avic.compare.gt` (COMPARE_GT) | A,B: compatible numeric units → bool | 5 bar > 4 bar → true | A=5 bar, B=4 °C → BAD, UNIT_DIMENSION_MISMATCH | Строгое > |
| `com.avic.compare.lt` (COMPARE_LT) | A,B: compatible numeric units → bool | 3 < 4 → true | равенство 4 < 4 → false; не-GOOD → propagate | Строгое < |
| `com.avic.analog.limit` (LIMIT) | IN,LOW,HIGH: same numeric dimension/unit | IN=12, LOW=0, HIGH=10 → 10 | LOW>HIGH → BAD, INVALID_LIMIT_RANGE | Clamp inclusive: ниже LOW → LOW, выше HIGH → HIGH |
| `com.avic.analog.scale` (SCALE) | IN/IN_MIN/IN_MAX share input dimension; OUT_MIN/OUT_MAX share output dimension | 5 from [0,10] to [0,100] → 50 | IN_MIN==IN_MAX → BAD, ZERO_INPUT_RANGE; non-finite → BAD | Linear transform; output clamp only when explicit parameter true; reversed ranges allowed if non-zero |
| `com.avic.logic.hysteresis` (HYSTERESIS) | IN,LOW,HIGH same numeric dimension; LOW < HIGH; state schema v1 | initial=false; IN crosses HIGH=10 with LOW=8 → true; then IN=9 → true | LOW>=HIGH → BAD, INVALID_HYSTERESIS_BAND; input COMM_LOST → hold last state, quality COMM_LOST, state unchanged | false→true at IN>=HIGH; true→false at IN<=LOW; between thresholds retain state; atomic state commit |
| `com.avic.output.boolean_sink` (BOOL_OUTPUT) | IN: bool; no OUT | GOOD true → sink observation true | non-GOOD input → no eligible sink value | Не пишет физический выход без отдельного authorized command path |
| `com.avic.output.float_sink` (FLOAT_OUTPUT) | IN: finite numeric + unit; no OUT | GOOD 22.0 °C → sink observation 22.0 °C | NaN / BAD / stale → not eligible | Не пишет физический выход без command authorization/fencing |

Примечание по температуре: абсолютная температура и температурная разность должны быть разными semantic dimensions/quantity kinds (например, °C и Δ°C). Если unit system пока не умеет affine units, такой vector остаётся обязательным отрицательным тестом до реализации корректной поддержки; нельзя считать °C обычным линейным множителем.

## 3. Дополнительные обязательные quality vectors

Эти векторы выполняются для каждого вычислительного блока, если его индивидуальная строка не задаёт более узкую зависимость:

1. Все входы GOOD → результат GOOD.
2. Один вход UNCERTAIN → UNCERTAIN, value отсутствует (для SELECT — только если это SEL или выбранная ветвь).
3. Один вход BAD → BAD, value отсутствует.
4. Один вход COMM_LOST → COMM_LOST, value отсутствует.
5. Два не-GOOD входа → deterministic quality priority COMM_LOST > BAD > UNCERTAIN; все причины остаются в diagnostics.
6. Отсутствующий обязательный вход → compile/deploy rejection, а не runtime default.
7. Явный descriptor default разрешён только для входов, где это безопасно и явно объявлено; default получает provenance DEFAULT и не маскируется под реальный field point.
8. Устаревший timestamp за пределами блока/графа freshness budget → UNCERTAIN или COMM_LOST согласно source policy; stale data никогда не считается свежим GOOD.

## 4. Обязательные diagnostics

Минимальные стабильные коды (не локализованный текст):

- `INPUT_NOT_CONNECTED`
- `INPUT_SOURCE_NOT_BOUND`
- `INPUT_QUALITY_NOT_GOOD`
- `INPUT_TYPE_MISMATCH`
- `UNIT_DIMENSION_MISMATCH`
- `UNIT_CONVERSION_NOT_DECLARED`
- `NON_FINITE_INPUT`
- `NON_FINITE_RESULT`
- `NUMERIC_OVERFLOW`
- `DIVIDE_BY_ZERO`
- `INVALID_LIMIT_RANGE`
- `ZERO_INPUT_RANGE`
- `INVALID_HYSTERESIS_BAND`
- `SCHEDULE_TYPE_UNRESOLVED`
- `SCHEDULE_UNAVAILABLE`
- `COMBINATIONAL_CYCLE`
- `STATE_SCHEMA_INCOMPATIBLE`
- `EXECUTION_DEADLINE_EXCEEDED`

Diagnostics имеют machine-stable code, severity, component instance ID, port ID (если применимо), cycle ID и correlation ID. Локализованное сообщение — presentation layer и не является идентификатором.

## 5. Migration / compatibility

- Старые aliases BOOL_INPUT и т.п. распознаются только в import/migration layer.
- При импорте старого графа каждый неподключённый вход, implicit default, dynamic type, unit ambiguity и sink side effect должен быть показан как migration finding.
- Нельзя автоматически превратить старый implicit 0/false в production default.
- Неоднозначный граф не публикуется в Station до явного исправления/подтверждения.
- Semantic version и digest контракта входят в descriptor, package lock и deployment manifest.
- Любое изменение портов, quality behavior, unit rules, state transition или error behavior требует новой semantic version; breaking changes — новой major version либо нового type ID.

## 6. Что требуется проверить автоматически

- Descriptor schema validation (JSON Schema Draft 2020-12).
- Semantic validation: уникальные port IDs, направленность, типы, required/default, единицы, quality policy, state schema, ABI/backend.
- Векторный runner: expected value, quality, diagnostic codes, output unit, state before/after.
- Property tests для AND/OR/NOT, comparisons, LIMIT, SCALE и arithmetic boundaries.
- Differential tests legacy-vs-contract только для явно совпадающих случаев; различия legacy поведения фиксируются как ожидаемые миграционные изменения.
- Повторяемость: одинаковый input snapshot + state + manifest должны давать идентичный результат и diagnostics.
- Rust implementation acceptance: те же vectors на x86_64 Windows/Linux и на поддерживаемом Controller target; timing/resource budgets проверяются отдельно.

## 7. Статус реализации

На момент создания документа:
- описан целевой semantic contract для всех 19 legacy types;
- описаны общие quality, unit, numeric safety, state и migration policies;
- Rust implementations, machine-readable vector runner, registry и production validator ещё не заявлены как реализованные;
- это документальный контрактный этап DEV344, не acceptance Rust Runtime.
