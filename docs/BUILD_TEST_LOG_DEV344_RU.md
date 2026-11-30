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
