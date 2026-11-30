# DEV344 — журнал FBD Semantic Contract и расширяемой Component Platform

Дата: 2026-11-30  
Тип работы: аудит текущих FBD authoring/compiler/simulation путей и фиксация обязательной архитектуры расширяемых блоков.

## Запрос владельца

Добавлять новые FBD-блоки без необходимости каждый раз менять AVIC Core или пересобирать Rust Station Runtime; поддерживать пользовательские/сторонние блоки, версионирование, обновление и удаление без повреждения существующих проектов.

## Что проверено в GitHub

Проверена ветка architecture/fbd-extensible-component-platform-dev344, основанная на head DEV343 9160c59d75725e5690a54683fc149e81a3390a00.

Исходники:
- avic_core/logic_fbd.py
- avic_core/logic_fbd_studio.py
- avic_core/runtime/fbd_execution.py
- avic_core/ui/app.py

Документы и тесты:
- docs/FBD_STUDIO_COMPILER_DEV95_RU.md
- tests/test_dev95_fbd_studio_compiler.py
- tests/test_dev96_fbd_math_blocks.py
- tests/test_dev97_fbd_scale_hysteresis.py
- tests/test_fbd_contract_dev82.py

## Результат аудита — текущие ограничения

1. FBDService.BLOCKS — статический словарь Python. LogicNode проверяет type через этот словарь; library() публикует его содержимое; get() использует его для портов; simulate() содержит отдельные ветви обработки конкретных типов.
2. FBD Studio хранит авторский граф отдельно от исполняемого Core FBD. Это полезное разделение, но сохранение произвольного Studio JSON не означает, что новый блок исполним.
3. Compiler DEV95 имеет ограниченный whitelist известных типов. Неизвестный PID_LOOP намеренно отклоняется; это подтверждено тестом test_fbd_studio_compiler_refuses_unknown_semantics_without_creating_core_document.
4. Существующие тесты DEV96/97 проверяют отдельные встроенные алгоритмы и stateful HYSTERESIS в Python simulation oracle. Они не доказывают package registry, сторонние расширения или переносимость на Rust/Controller.
5. Текущие Python FBD paths помечены DEV343 как legacy/transition и не могут стать вторым production runtime.

## Архитектурное решение

Создан документ docs/architecture/AVIC_FBD_COMPONENT_EXTENSION_ARCHITECTURE_DEV344_RU.md.

Зафиксировано:
- независимый Component Catalog, Package Manager, Type Registry, Semantic Contract, Canonical IR/Validator и Rust Station Runtime;
- namespaced immutable type IDs, SemVer, descriptor/semantic digests, package/publisher digests;
- четыре вида компонентов: системные Rust, изолированные алгоритмические расширения, составные FBD blocks/macros и metadata/resource packages;
- стабильный versioned Component ABI; WASM/WASI рассматривается как изолированный backend, но допуск к Controller/real-time только после WCET/resource/determinism acceptance;
- составные блоки разворачиваются в canonical IR и не создают собственный scheduler;
- side-by-side versions, immutable runtime snapshots, staged activation, reference-aware retirement;
- удаление из Palette не удаляет используемую проектом версию;
- подписанные пакеты, provenance/SBOM, quotas, fail-closed dependency and capability validation;
- Manifest DEV343 ссылается на точные type/package versions and digests;
- единая семантика Server/Controller, без Python fallback и dual runtime.

## Изменённые файлы

- Добавлен docs/architecture/AVIC_FBD_COMPONENT_EXTENSION_ARCHITECTURE_DEV344_RU.md.
- Добавлен этот журнал docs/BUILD_TEST_LOG_DEV344_RU.md.
- Обновлён docs/architecture/LEGACY_IMPLEMENTATION_REGISTER_RU.md: статический Python FBD registry/compiler/simulator отмечены как переходная реализация, не целевая extensibility model.
- Обновлён DEV343 Manifest document ссылкой на обязательный Component Package/Registry contract и точные digests.

## Проверки и ограничения

- Выполнен документально-кодовый аудит GitHub исходников и связанных тестов.
- В рамках этого шага код исполнения не изменялся.
- Локальные pytest/compileall и CI не запускались; прохождение тестов не заявляется.
- Component Package Manager, signature verifier, Type Registry, stable ABI, WASM host, canonical IR и Rust extension host пока не реализованы.
- PR является архитектурным этапом. Следующий кодовый этап обязан реализовать contract/schema/tests, а не добавлять новые блоки в Python FBDService.BLOCKS.

## Следующие задачи

1. Завершить DEV344 semantic inventory: все block types, ports, units, quality/state semantics, error behavior, vectors.
2. Сформировать Component Descriptor schema и SDK contract.
3. DEV345: включить package lock/dependency closure/type digests в canonical IR и validator.
4. DEV346: реализовать Rust extension ABI/host с quotas, deadline and deterministic execution tests.


## Продолжение DEV344 — Descriptor Schema и аудит блока

Добавлено:
- `schemas/fbd-component-descriptor.schema.json` — JSON Schema Draft 2020-12 для versioned Component Descriptor v1.0.0;
- `examples/fbd-components/and.component.json` — пример descriptor AND;
- `docs/architecture/FBD_LEGACY_BLOCK_SEMANTICS_INVENTORY_DEV344_RU.md` — инвентаризация 19 legacy типов, фактической simulation семантики и пробелов;
- архитектурный документ дополнен машинным контрактом Descriptor и ссылкой на inventory.

Схема различает component descriptor и package manifest; поддерживает sink-компоненты без output ports. JSON Schema проверяет структуру, но semantic validator отдельно обязан проверять уникальность ID портов/параметров, единицы, state schema, ABI/backend и test vectors.

Проверки:
- исходники и simulator body прочитаны через GitHub;
- JSON schema и example сформированы как отдельные артефакты;
- исполняющий код не менялся;
- JSON Schema validator, pytest, compileall и CI пока не запускались. Не заявляется прохождение тестов.

Ограничения остаются: descriptor registry, package loader, signature verification, semantic validator, canonical IR и Rust extension host не реализованы.


## Продолжение DEV344 — Semantic Contract и тест-векторы 19 блоков

Добавлен `docs/architecture/FBD_SEMANTIC_TEST_VECTORS_DEV344_RU.md`.

Зафиксировано:
- единый signal envelope: typed value, quality, timestamp, provenance, unit;
- fail-closed quality policy и детерминированный приоритет COMM_LOST > BAD > UNCERTAIN с сохранением всех diagnostic causes;
- запрет неявных defaults, bool/number coercion, NaN/Inf и неявных unit conversions;
- правила размерностей для ADD/SUB/MUL/DIV/COMPARE, включая отдельную семантику абсолютной температуры и температурной разности;
- точные правила SELECT для выбранной ветви;
- state lifecycle и переходы HYSTERESIS с atomic commit;
- отсутствие физического write authority у BOOL_OUTPUT/FLOAT_OUTPUT;
- позитивные/негативные векторы для всех 19 legacy aliases, общие quality vectors, стабильные diagnostic codes и migration requirements.

Проверки:
- документ создан в feature branch DEV344;
- machine-readable test runner, JSON Schema validator, pytest, compileall и CI в этом шаге не запускались;
- это нормативный draft semantic contract, а не утверждение о реализованных Rust-блоках или окончательно пройденном acceptance.

Следующий шаг:
1. Перевести vectors в машинно-читаемый формат и валидировать их схемой.
2. Добавить contract-level tests на независимом от Python production runtime слое.
3. Сверить test vectors с descriptor schema; только после этого переходить к DEV345 Canonical IR/package lock.


## Продолжение DEV344 — машинно-читаемые semantic vectors

Добавлены:
- `tests/fixtures/fbd-semantic-vectors-dev344.json` — 19 legacy block types, 38 vectors (позитивные, негативные и stateful cases);
- `schemas/fbd-semantic-vector-suite.schema.json` — JSON Schema Draft 2020-12 для suite.

В наборе явно представлены quality outcomes, значения, единицы, diagnostics, state transitions и запрет физической записи для sink-блоков. Для SELECT проверяется, что quality невыбранной ветви не блокирует выбранный GOOD результат; для HYSTERESIS — удержание последнего состояния без state mutation при COMM_LOST.

Проверка текущего шага:
- JSON suite и JSON Schema повторно прочитаны из GitHub и успешно разобраны как JSON;
- проверено наличие 19 блоков и 38 vectors;
- полноценная проверка JSON Schema validator ещё не выполнялась;
- vectors пока не исполняются тестовым runner; pytest/compileall/CI не запускались;
- production runtime code не менялся.

Следующий шаг — добавить исполняемый contract test runner и schema validation, затем связать проверенные vectors с DEV345 IR. До этого semantic suite остаётся draft, а не runtime acceptance.
