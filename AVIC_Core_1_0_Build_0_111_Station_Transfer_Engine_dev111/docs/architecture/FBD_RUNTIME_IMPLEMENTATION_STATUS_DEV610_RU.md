# AVIC FBD Runtime — статус реализации DEV602–DEV615

Дата: 04.12.2026  
Статус: **IMPLEMENTED FOUNDATION / NOT PRODUCTION ACCEPTED**  
Ветка: \`fix/runtime-ci-acceptance-2026-12-04\`  
PR: #150 (Draft)

Этот документ разделяет реально внесённую реализацию, написанные тесты и оставшиеся production gates. Наличие кода или тестового сценария не означает прохождение CI или production acceptance.

## 1. Реализовано в Rust Engineering Core

Путь: \`rust/avic-engineering-core/src/lib.rs\`

- Versioned Block Type Registry с ключом \`(type_id, version)\`.
- Проверка ID, уникальности портов, направлений и cardinality.
- Проверка точного ScalarType и Unit; неявное преобразование единиц запрещено.
- Graph Validator: block/port resolution, duplicate connection/input detection, required input coverage, combinational cycle rejection.
- Детерминированный FBD IR с версией схемы и компилятора.
- Стабильная сортировка блоков/соединений и топологический порядок комбинаторных узлов.
- Явное отделение stateful узлов.

Начальные BlockType contracts: AND, OR, NOT, DELAY и внешний Boolean Input. Это не полная библиотека блоков.

## 2. Реализовано в Rust Station Runtime

Пути:
- \`rust/avic-system-runtime/src/fbd_runtime.rs\`
- \`rust/avic-system-runtime/src/station_runtime.rs\`

- FBD Execution Engine находится в System Runtime, а не в Python и не в Engineering Core.
- Runtime повторно строит graph из IR, компилирует его и сравнивает с canonical IR перед принятием.
- Исполняются Boolean AND, OR, NOT и DELAY.
- Typed signal envelope на уровне FBD Runtime различает Bool и F64; сохраняет quality, source timestamp, source sequence, Station Generation и Artifact ID.
- Исполняются F64 ADD/SUBTRACT/MULTIPLY/DIVIDE и GREATER_THAN/LESS_THAN. Результаты F64 публикуются в canonical Station Points как JSON numbers.
- DELAY публикует значение предыдущего завершённого scan; новое состояние коммитится после полного scan.
- Внешние Boolean и F64 Input принимаются только для объявленных input blocks.
- Вход fenced по Station Generation, Artifact ID и монотонной sequence.
- Quality GOOD/UNCERTAIN/BAD/COMM_LOST распространяется по Boolean-операциям. BAD и COMM_LOST не дают Boolean value.
- Есть верхний предел количества блоков, scan execution budget и fail-closed fault при превышении.
- Periodic scheduler использует monotonic Instant, допускает только один scan за poll и пропускает опоздавшие периоды без catch-up burst.
- Station Runtime требует настроенный scheduler, если FBD engine установлен.
- FBD outputs можно привязать к canonical Station Points; публикация результатов выполняется единым Station Runtime owner и сохраняет quality, source timestamp, Generation и scan sequence.
- Новый Generation очищает FBD engine и его point bindings.

## 3. Тесты, добавленные в код

Добавлены тестовые сценарии для:
- Boolean NOT execution;
- external input Generation / Artifact / sequence fencing;
- DELAY previous-scan semantics;
- propagation of UNCERTAIN;
- отказа выдавать Boolean value при COMM_LOST;
- превышения block budget и faulted state;
- F64 arithmetic/comparison, propagation of source timestamp/quality/generation/artifact;
- rejection of NaN/Infinity/type mismatch, divide-by-zero and overflow handling;
- canonical IR admission;
- scheduler missed-period coalescing и запрета нулевого/чрезмерного периода;
- Station Runtime Point publication;
- Generation fencing и обязательной настройки scheduler.

**Результат CI для последнего HEAD должен быть проверен отдельно.** До завершения Windows и Linux jobs эти тесты считаются написанными, но не подтверждёнными исполнением.

## 4. Что ещё НЕ реализовано

- Полный typed signal envelope с source/provenance chain, type/unit metadata и runtime timestamps по всему графу.
- Numeric execution для I8–U64 и F32, unit-aware arithmetic/conversion blocks и полная точность/округление для финансовых или метрологических типов.
- Для текущих F64 blocks: NaN/Infinity на входе отклоняются; divide-by-zero и non-finite arithmetic results дают BAD без числового значения.
- Остальные Compare/Math blocks за пределами начального F64 набора, selector, timer, latch, edge, PID, HVAC и прочие standard blocks.
- Параметры блоков и сериализуемая canonical model страниц/блоков/связей.
- Полная task model: execution domains, priority, phase, per-task deadlines, watchdog и независимые fault domains.
- Загрузка FBD IR из подписанного Station Artifact через production stage/validate/activate pipeline. Сейчас engine получает registry/IR от вызывающего кода.
- Подключение external FBD inputs к authenticated Worker ingress и canonical Point subscription. Сейчас имеется fenced Station Runtime API, но production ingress adapter ещё должен его вызывать.
- Command outputs. Ни один FBD output не может напрямую писать в C Worker; будущая команда обязана идти через LEASE → ARB → VALID Command Gateway/Engine.
- Windows/Linux E2E: artifact → activation → authenticated Worker input → scheduled FBD execution → Point publication → controlled command path.
- Python FBD retirement. Legacy Python consumers остаются до миграции и доказанной E2E эквивалентности.

## 5. Production acceptance gates

FBD Runtime нельзя объявлять production-ready, пока не выполнено всё следующее:

1. CI Windows + Linux: fmt, tests, Clippy без ошибок.
2. Signed Artifact resolver и transactional activation подключены к Runtime Host.
3. Только активный Artifact ID/Generation может установить FBD engine.
4. Authenticated Worker ingress доставляет точки в external FBD input с provenance и quality.
5. Scan scheduler встроен в Station Runtime main loop с измеряемыми deadline/overrun metrics.
6. Point publication проходит через canonical Point ownership без обходов.
7. Полный standard-block golden corpus одинаково проходит на Windows и Linux.
8. Fault injection покрывает stale generation, bad quality, scan overrun, restart, artifact rollback и потерю входных данных.
9. Production command output проходит только через Command Gateway; прямой путь к Worker отсутствует.
10. Python consumers переключены на Rust API; только после этого legacy execution отключается.

## 6. Текущий статус

| Область | Статус |
|---|---|
| Type system / Graph Validator | IMPLEMENTED FOUNDATION |
| Deterministic IR compiler | IMPLEMENTED FOUNDATION |
| Boolean execution | IMPLEMENTED FOUNDATION |
| F64 arithmetic / comparison | IMPLEMENTED FOUNDATION |
| DELAY state boundary | IMPLEMENTED FOUNDATION |
| Scan scheduler | IMPLEMENTED FOUNDATION |
| Station Point output binding | IMPLEMENTED FOUNDATION |
| Windows/Linux test execution | Linux Runtime + Windows/Linux Engineering Core PASS; Windows Runtime blocked by Host Control Named Pipe response-close regression; rerun after DEV607 fix |
| Artifact activation integration | NOT IMPLEMENTED |
| Authenticated Worker input integration | NOT IMPLEMENTED |
| Full block library / numeric semantics | NOT IMPLEMENTED |
| Production acceptance | NOT ACCEPTED |

Никакие ограничения этого документа не снимают требования нормативного ADR Rust FBD Engine и ADR Critical Runtime/Data Plane.
