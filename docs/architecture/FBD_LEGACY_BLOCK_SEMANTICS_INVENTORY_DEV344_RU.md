# DEV344 — Инвентаризация существующих FBD-блоков и семантики

Дата: 2026-11-30  
Источник аудита: `avic_core/logic_fbd.py`, `avic_core/logic_fbd_studio.py`, DEV95–DEV97 tests.  
Статус: описание фактического legacy behavior и целевого контракта; не утверждение о наличии Rust implementations.

## 1. Текущий каталог

В `FBDService.BLOCKS` обнаружено 19 типов. Studio compiler содержит соответствующий whitelist из 19 имён. Наличие типа в редакторе/каталоге не доказывает production readiness.

| Legacy type | Входы | Выходы | Категория | Особенности / статус |
|---|---|---|---|---|
| BOOL_INPUT | — | OUT: bool | Digital | Виртуальный вход; разрешён override только в simulation |
| FLOAT_INPUT | — | OUT: float | Analog | Виртуальный конечный числовой вход; simulation override |
| POINT_INPUT | — | OUT: dynamic | Points | Тип определяется реальной точкой; legacy simulation принимает только GOOD и value != null |
| SCHEDULE | — | OUT: dynamic | Schedule | Тип зависит от BOOLEAN/NUMERIC/STRING/ENUM; intent-only, без field write |
| AND | A: bool, B: bool | OUT: bool | Logic | Комбинаторный |
| OR | A: bool, B: bool | OUT: bool | Logic | Комбинаторный |
| NOT | IN: bool | OUT: bool | Logic | Комбинаторный |
| ADD | A: float, B: float | OUT: float | Math | Числовая операция |
| SUB | A: float, B: float | OUT: float | Math | Числовая операция |
| MUL | A: float, B: float | OUT: float | Math | Числовая операция |
| DIV | A: float, B: float | OUT: float | Math | Ошибка при знаменателе 0 |
| SELECT | SEL: bool, A: float, B: float | OUT: float | Logic | Выбирает A при SEL=true, иначе B |
| COMPARE_GT | A: float, B: float | OUT: bool | Compare | Строгое сравнение > |
| COMPARE_LT | A: float, B: float | OUT: bool | Compare | Строгое сравнение < |
| LIMIT | IN: float, LOW: float, HIGH: float | OUT: float | Analog | Ошибка при LOW > HIGH; границы включены |
| SCALE | IN, IN_MIN, IN_MAX, OUT_MIN, OUT_MAX: float | OUT: float | Analog | Линейное масштабирование; ошибка при IN_MIN == IN_MAX; clamp_output опционален |
| HYSTERESIS | IN, LOW, HIGH: float | OUT: bool | Logic | Stateful; LOW < HIGH; initial_state; переключение на HIGH/LOW |
| BOOL_OUTPUT | IN: bool | — | Data | Sink; принимает результат, field write не реализован этим legacy simulator |
| FLOAT_OUTPUT | IN: float | — | Data | Sink; принимает результат, field write не реализован этим legacy simulator |

## 2. Зафиксированное поведение legacy simulation

Из `FBDService.simulate()`:
- входы simulation могут переопределять только виртуальные `*_INPUT`, кроме `POINT_INPUT`;
- `POINT_INPUT` читает Point Runtime и отклоняет quality != GOOD либо отсутствующее значение;
- `SCHEDULE` читает локальное расписание станции и помечает результат как `INTENT_ONLY_NO_FIELD_WRITE`;
- отсутствующие входные соединения сейчас получают неявные значения `false`, `0` или пустую строку в зависимости от типа;
- `DIV` запрещает деление на ноль;
- `LIMIT` запрещает LOW > HIGH;
- `SCALE` запрещает нулевой входной диапазон, clamp output включается параметром;
- `HYSTERESIS` хранит состояние по node ID; предыдущее состояние копируется в рабочую копию и фиксируется только после успешного прохода;
- если за проход не удаётся вычислить ни один ожидающий узел, симуляция сообщает о цикле или незамкнутой зависимости;
- `BOOL_OUTPUT/FLOAT_OUTPUT` — sink-блоки без выходных портов.

Это legacy simulation oracle, а не утверждённая production семантика Rust Runtime. Не переносить неявные defaults и исключения качества автоматически: их нужно утвердить как явные правила Semantic Contract.

## 3. Семантические пробелы, которые нельзя скрыть

1. **Quality:** legacy simulator не распространяет GOOD/BAD/UNCERTAIN/COMM_LOST по графу. Для POINT_INPUT он жёстко отклоняет всё, кроме GOOD. Целевой контракт должен передавать value + quality + timestamp + provenance и задавать политику каждого блока.
2. **Units:** legacy ports используют только bool/float/any. Размерность и совместимость единиц при соединении не проверяются. DEV345 validator обязан запретить несовместимые размерности и явно описать преобразования.
3. **Required inputs:** simulator подставляет false/0 при неподключённом входе. Для production графа обязательные входы должны иметь явный default или быть подключены; скрытая подстановка запрещается.
4. **Dynamic types:** POINT_INPUT и SCHEDULE должны разрешать конкретный тип на этапе compile/deploy; тип `any` не может бесконтрольно проходить в safety-critical chain.
5. **State identity:** HYSTERESIS state keyed by node ID — недостаточно для безопасной миграции, копирования, версии схемы и restart. Нужны component instance ID, state schema version и migration policy.
6. **Execution order:** legacy simulator вычисляет готовые узлы итеративно через pending set. Для Rust нужен канонический deterministic schedule/topological order и формализованная политика циклов.
7. **Error behavior:** ошибки сейчас представлены Python exceptions; в Rust контракте требуются типизированные diagnostics и quality outcomes без необработанных исключений в цикле.
8. **Overflow/non-finite:** арифметические блоки нуждаются в явной политике NaN/Inf/overflow, переполнения integer типов и деления на ноль.
9. **Output ownership:** sink-блоки сами по себе не должны получать право на field write. Физические команды проходят через отдельные command ownership/fencing policies Rust Station Runtime.

## 4. Канонические идентификаторы

Для новых пакетов применяются namespaced IDs, например `com.avic.logic.and`, `com.avic.math.divide`, `com.avic.hvac.pid`. Старые короткие имена сохраняются как legacy aliases в миграционном слое, но не становятся глобальными ID и не используются как идентичность типа в новом IR.

## 5. Следующий шаг

DEV344 должен утвердить semantic test vectors для каждого поддерживаемого блока и описать state/quality/error behavior. DEV345 должен компилировать только полностью разрешённые descriptors, exact package digests и явные conversions. Пока контракт не подтверждён, неизвестные и неоднозначные блоки отклоняются fail-closed.
