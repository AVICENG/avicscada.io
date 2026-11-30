# DEV344 — Расширяемая платформа FBD-компонентов AVIC

Дата: 2026-11-30  
Статус: обязательное архитектурное решение для дальнейшей реализации. Это не заявление о том, что загрузчик расширений или Rust plugin host уже реализованы.

## 1. Цель и неизменяемый принцип

AVIC должен позволять добавлять новые FBD-блоки без изменения исходного кода AVIC Core, без выпуска новой версии всего Core и без пересборки Rust Station Runtime для каждого нового алгоритма.

**Каталог блоков не является частью списка, зашитого в ядро.** Runtime исполняет компоненты через стабильный версионируемый контракт. Поставляемые пакеты объявляют свои типы, версии, порты, семантику, зависимости, ресурсы и целевые возможности.

Это одинаково относится к Server Station и Controller Station. Различия целей выражаются через Host Capabilities и проверку совместимости, а не через разные определения одного блока.

## 2. Модель расширения — четыре вида компонентов

| Вид | Кто создаёт | Как исполняется | Нужна ли пересборка Runtime |
|---|---|---|---|
| Встроенный системный | Команда AVIC | Доверенная реализация Rust в составе Runtime | Да, если меняется сам встроенный исполнитель |
| Пакет алгоритмических блоков | AVIC или сторонний разработчик | Изолированный extension backend со стабильным ABI | Нет, если ABI уже поддержан целевым Runtime |
| Составной блок / Macro | Инженер или библиотека | Разворачивается в граф стандартных компонентов и canonical IR | Нет |
| Пакет метаданных/ресурсов | AVIC или разработчик | Palette, иконки, документация, шаблоны, schemas | Нет |

Новый PID, фильтр, математический алгоритм или специализированный HVAC-компонент не должен автоматически становиться системным блоком Rust. По умолчанию это пакет расширения. Системный Rust-блок нужен только там, где функция требует доверенного низкоуровневого доступа, особого исполнения или доказанной детерминированности, недоступной extension backend.

## 3. Архитектурные слои

1. **FBD Component Catalog** — обнаруживает установленные пакеты и формирует Palette. Не исполняет блоки.
2. **Package Manager** — проверяет подпись, происхождение, digest, зависимости, версии и права установки. Устанавливает пакет в staging.
3. **Component Type Registry** — реестр type_id + type_version, descriptor digest, publisher, package digest, backend и compatibility.
4. **FBD Semantic Contract** — каноническое описание портов, типов, единиц, quality, state, execution semantics, diagnostics и тестовых векторов.
5. **Canonical IR / Compiler / Validator** — разрешает типы через Registry, проверяет связи и компилирует граф. IR ссылается на точные версии типов и семантики.
6. **Rust Station Runtime** — единственный production исполнитель. Extension Host вызывает только поддерживаемые изолированные backend реализации и контролирует бюджет исполнения.
7. **Host Capabilities** — сообщает, какие ABI, backend, версии компонентов, ресурсы, архитектуры и ограничения реально поддерживаются данным Host.

Catalog, Registry и Package Manager не являются владельцами production values, FBD scheduling или команд физическим выходам. Эти полномочия остаются у Rust Station Runtime.

## 4. Идентификаторы и версии

Каждый компонент обязан иметь:
- глобально уникальный namespaced type_id, например com.avic.hvac.pid;
- неизменяемый type_version по SemVer;
- descriptor_version — версия формата описания;
- semantic_contract_version;
- execution_abi;
- publisher_id, package_id, package_version, package_digest;
- implementation_kind и target_capabilities;
- ports, properties, state_schema, resource_limits;
- compatibility и deprecation metadata.

После публикации содержимое конкретной версии компонента неизменяемо. Нельзя переиспользовать type ID для другой функции, менять тип/направление порта или смысл параметра в той же версии. Несовместимое изменение требует новой major version или нового type ID. ID и версии не переиспользуются после удаления.

Ссылки из проекта всегда точные: type_id, type_version, descriptor/semantic digest и package digest. Диапазон версий допустим только при разрешении зависимости на этапе сборки; собранный Deployment Package фиксирует точный digest.

## 5. Исполняемые расширения и ABI

Для алгоритмических расширений целевая модель — изолированный, версионируемый Component ABI с возможностью WASM/WASI backend. Конкретный ABI и профиль WASM должны быть отдельным техническим контрактом DEV345/DEV346 и проверяться на реальных Server/Controller targets.

Обязательные ограничения extension execution:
- нет произвольного доступа к ОС, файловой системе, сети, сокетам, shell и секретам;
- нет прямой записи в field I/O, Point Runtime или command ownership;
- входы поступают как ограниченный snapshot, выходы возвращаются как результат вычисления;
- состояние компонента принадлежит Station Runtime и сериализуется по state_schema;
- фиксированные memory/fuel/instruction/time budgets и максимальный размер входов/выходов;
- нет блокирующего I/O и недетерминированных внешних вызовов в цикле;
- deadline/overrun ведёт к определённой политике качества/ошибки и не может блокировать остальные задачи;
- capability и ABI проверяются до deployment; unsupported backend/type/version — fail-closed.

WASM сам по себе не доказывает real-time determinism. Поэтому расширение не допускается на Controller или в критический цикл только по факту компиляции в WASM: нужны измерения WCET/latency, ресурсные пределы, deterministic test vectors и acceptance на каждом target profile. Пока это не доказано, соответствующая capability отсутствует и deployment отклоняется. Никакого Python fallback.

Встроенные Rust реализации остаются доверенным классом компонентов и поставляются вместе с Runtime. Добавление такого компонента может требовать обновления Runtime, но это исключение, а не общий способ расширения библиотеки.

## 6. Составные блоки

Составной блок — сохранённый, версионируемый подграф из уже известных компонентов:
- имеет внешние typed input/output ports;
- хранит внутренний граф и зависимости на точные версии компонентов;
- имеет собственные свойства и defaults;
- может иметь вложенные составные блоки с ограничением глубины и обнаружением рекурсии;
- компилируется/разворачивается в canonical IR до deployment;
- не содержит скрытого второго scheduler или независимого Point Runtime.

Рекурсивное включение, циклические зависимости пакетов и неограниченное раскрытие макросов запрещены. Составной блок может распространяться отдельным пакетом и отображаться в Palette как обычный компонент.

## 7. Установка, обновление и удаление

Жизненный цикл пакета: DISCOVERED -> VERIFIED -> STAGED -> INSTALLED -> AVAILABLE -> DEPRECATED -> RETIRED.

- Установка сначала проверяет подпись, digest, publisher trust, schema, ABI, dependencies и target compatibility.
- Пакет устанавливается в staging; активный каталог меняется атомарно на согласованной ревизии.
- Работающая Station использует неизменяемый snapshot разрешённых зависимостей. Нельзя менять реализацию блока посреди execution cycle.
- Добавление пакета не требует пересборки Core/Runtime, если нужный ABI/backend уже поддержан; activation выполняется через контролируемую процедуру, без обещания произвольной hot-load в активный цикл.
- Обновление side-by-side: старые и новые версии могут сосуществовать. Проект продолжает использовать зафиксированную версию, пока инженер не выполнит проверенную миграцию.
- Удаление из Palette/каталога не удаляет пакет, пока на него ссылаются проекты, deployment revisions, rollback slots или audit artifacts.
- Физическое удаление разрешено только после reference scan, нулевого числа активных/rollback зависимостей, архивирования provenance и подтверждения оператора.
- Если пакет недоступен, подпись неверна или версия отсутствует, Station не подменяет компонент похожим типом и не исполняет неизвестную семантику.

**Удаление из каталога ≠ удаление из проектов.** Сохранённые проекты остаются воспроизводимыми благодаря точным package/type digests и retention policy.

## 8. Совместимость и deployment

Manifest DEV343 должен ссылаться на точные type_id/type_version, semantic contract version/digest, package ID/version/digest and publisher, требуемый execution ABI/backend, target capabilities и resource budgets.

Host Capabilities сообщает фактическую поддержку component package, ABI/backend, target profile, архитектуру, лимиты памяти/времени и state persistence. Validator выполняет fail-closed проверку до активации.

Server Station и Controller Station используют одну семантику и IR. Если компонент доступен на Server, но не поддерживается Controller, это явно отображается как несовместимость target. Нельзя молча пропускать блок, заменять его другим или исполнять часть графа на Python.

## 9. Безопасность цепочки поставки

- Только подписанные пакеты от доверенных издателей или явно разрешённые локальные пакеты в commissioning/development режиме.
- Проверка signature, digest, publisher, revocation status, dependency closure и anti-rollback.
- SBOM, версия SDK/ABI, build provenance и лицензия пакета.
- Запрет произвольных native DLL/SO и Python entrypoints в производственном extension path.
- Изоляция backend и resource quotas; отдельный security review для системных Rust-компонентов.
- Полный audit install/update/enable/disable/retire и действий с зависимостями.
- Секреты и реальные endpoint credentials не входят в пакет.

## 10. Известное текущее состояние кода — не путать с целевой моделью

Аудит ветки DEV343 выявил:
- FBDService.BLOCKS в avic_core/logic_fbd.py — статический Python dictionary; LogicNode проверяет тип через него, library() строит из него Palette, get() берёт из него порты, а simulate() содержит ветвление по известным типам.
- FBDStudioService сохраняет авторский граф отдельно от исполняемого графа; валидация структуры Studio не равна проверке наличия исполняемой семантики.
- compile_preview/compile_to_core не принимают произвольный новый type ID автоматически: неподдерживаемые типы отклоняются, что подтверждено DEV95 тестом неизвестного PID_LOOP.
- FBDExecutionService и FBDService.simulate() — Python legacy/engineering simulation paths, не целевой production executor.
- Текущие тесты покрывают известные hard-coded блоки и конкретные compiler whitelist mappings; они не доказывают модульную регистрацию внешних компонентов.

Следовательно, текущая реализация **не является расширяемой платформой компонентов**. Нельзя просто добавлять типы в FBDService.BLOCKS и считать задачу решённой. Этот словарь, Python simulation dispatch и compiler whitelist — переходные реализации для сохранения совместимости до построения Registry/IR/Rust extension host.

## 11. Этапы разработки

- **DEV344:** аудит FBD семантики; Component Descriptor, IDs/versioning, typed ports, units, quality, state, execution contract, extension/package model, deterministic test vectors. Никакого production Python plugin path.
- **DEV345:** canonical CPU-independent IR; ссылки на точные component descriptors/digests; package lockfile; compiler/validator; unknown component fail-closed; dependency closure.
- **DEV346:** Rust Station Runtime; stable extension ABI/host; deterministic isolated execution; resource quotas, state lifecycle, deadline/overrun; встроенные системные блоки.
- **DEV347:** перевод Server Station целиком на Rust и staged package activation.
- **DEV348–350:** подписанный deployment, Controller profile, проверка поддерживаемых extension backends и field acceptance.

## 12. Обязательные acceptance criteria

1. Новый совместимый компонентный пакет устанавливается и появляется в Palette без изменения/пересборки Core и Runtime.
2. Проект сохраняет точную версию блока и package digest; обновление каталога не меняет его поведение.
3. Старый проект продолжает разрешаться при наличии сохранённой версии, даже если версия снята с публикации.
4. Удаление пакета блокируется, пока есть project/deployment/rollback references.
5. Неизвестный, неподписанный, несовместимый или отозванный пакет блокирует compile/deploy fail-closed.
6. Один и тот же semantic test vector даёт одинаковый результат на поддерживаемых Server/Controller targets.
7. Stateful extension сохраняет и мигрирует состояние только по явной версии state schema; невалидная миграция блокирует activation.
8. Превышение ресурсов/deadline не может повесить цикл или дать несанкционированную команду.
9. Нет Python production fallback, dual execution owner или прямого field I/O из extension.
10. Package install/update/retire и resolution decisions попадают в audit.

## 13. Архитектурное решение

**AVIC FBD Component Platform должна быть открытой по расширению, но закрытой по безопасности и семантической неопределённости.** Разработчик может добавлять блоки независимо от Core; Runtime исполняет только подписанные и проверенные версии через поддерживаемый ABI; проект сохраняет точные зависимости; Server и Controller используют одну семантику и fail-closed capability validation.


## 14. Component Descriptor v1.0.0 — машинный контракт

Добавлены machine-readable schema и пример:
- `schemas/fbd-component-descriptor.schema.json`
- `examples/fbd-components/and.component.json`

Descriptor описывает ровно один immutable type/version. Package manifest (издатель, подпись, digest, зависимости и набор файлов) является отдельным объектом и не смешивается с descriptor компонента.

### Обязательные группы данных
- Identity: namespaced type ID, immutable SemVer, display metadata.
- Semantic version: независимая версия FBD semantic contract.
- Execution: kind, backend, ABI, determinism, state model, optional resource budgets.
- Ports: stable port IDs, direction, data type, unit, cardinality, required/default and quality metadata.
- Parameters: stable IDs, data type, mutability, constraints and defaults.
- State schema: explicit versioned schema for stateful blocks; absent/null for stateless blocks.
- Quality policy: accepted qualities, propagation rule and invalid-input behavior.
- Diagnostics: stable machine-readable diagnostic codes and severity.
- Compatibility: minimum runtime ABI, supported Station targets and required capabilities.
- Test vectors: inputs, expected outputs, quality and optional state snapshots.

### Важные ограничения схемы
JSON Schema проверяет форму и локальные ограничения descriptor, но не доказывает исполняемую семантику. Отдельный semantic validator обязан проверять уникальность port_id/parameter_id, направление связей, типы/единицы, полноту state schema, соответствие backend/ABI и consistency test vectors. Эти проверки входят в DEV345/DEV346 acceptance.



## 15. Фактическая инвентаризация legacy-блоков

Текущий FBD catalog содержит 19 типов: BOOL_INPUT, FLOAT_INPUT, POINT_INPUT, SCHEDULE, AND, OR, NOT, ADD, SUB, MUL, DIV, SELECT, COMPARE_GT, COMPARE_LT, LIMIT, SCALE, HYSTERESIS, BOOL_OUTPUT, FLOAT_OUTPUT.

Подробные порты, фактическое поведение legacy simulation и семантические пробелы зафиксированы в `FBD_LEGACY_BLOCK_SEMANTICS_INVENTORY_DEV344_RU.md`.

Ключевые расхождения, требующие явного решения до Rust parity:
- quality не распространяется по legacy graph; POINT_INPUT принимает только GOOD;
- units/dimensions отсутствуют в типах legacy ports;
- неподключённые входы получают неявные false/0;
- POINT_INPUT/SCHEDULE имеют динамический тип;
- HYSTERESIS state привязан к node ID и не имеет versioned migration schema;
- порядок вычисления legacy pending set не является каноническим schedule;
- Python exceptions не являются допустимой production error model;
- sink-блоки не дают права на физическую запись.
