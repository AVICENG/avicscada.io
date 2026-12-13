# Рабочее направление: FBD и управление

## Цель
Реализовать в AVIC инженерную цепочку FBD: типы и контракты блоков → проверка схемы → компиляция в versioned FBD IR → исполнение Rust Station Runtime.

## Область работ
- BlockTypeRegistry и versioned contracts: входы, выходы, типы, единицы, default/required, семантика качества.
- FBD model: блоки, соединения, порядок/граф зависимостей, параметры, версии.
- Compiler/validator: типизация, несовместимые соединения, циклы, диагностика с адресами узлов.
- Runtime Scheduler и исполнение блоков в Rust; quality/timestamp/generation/artifact fencing.
- Библиотека базовых logic/math/compare/conversion/timer/latch/select/HVAC blocks.
- Тесты детерминизма, границ, качества сигналов, ошибок и совместимости версий.

## Не входит
- HTML-редактор WireSheet и визуальная компоновка (ветка workbench).
- Физический I/O и владение портами (ветка drivers).
- Прямое исполнение FBD в C workers или JavaScript.
- Python-код, Python UI, Python tests/harness/build tooling.

## Архитектурные владельцы
Rust Engineering Core владеет моделью, типами, validation и compiler. Rust Station Runtime владеет Scheduler и исполнением. C workers только предоставляют protocol I/O через утверждённые Rust interfaces.

## Последовательность
1. Проверить существующие FBD IR, registry, compiler и runtime API; не создавать параллельную модель.
2. Составить каталог блоков: подтверждённые Niagara manifest классы отдельно от AVIC-native предложений.
3. Зафиксировать контракты каждого блока и тест-векторы.
4. Реализовывать семейства небольшими атомарными изменениями.
5. Проверить Linux/Windows fmt, test, clippy и architecture gate на точном HEAD.

## Критерии готовности
- Каждый блок имеет стабильный versioned contract, валидатор и runtime evaluator либо явно помечен как unsupported.
- Unit/integration tests покрывают нормальные, граничные и ошибочные случаи.
- Никаких readiness процентов за документацию или планы: учитывать только проверенный код и тесты.
- Merge только через PR с точным SHA и зелёными обязательными CI.

## Источники
- docs/NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md
- docs/NIAGARA_MODULE_EVIDENCE_REGISTER_RU.md
- Niagara evidence: wiresheet-wb, control-rt/ux/wb, kitControl-rt/ux/wb, kitIo-rt/ux/wb.
- Ограничение: manifest подтверждает классы/зависимости, но не полные Niagara slot/port schemas и алгоритмы.
