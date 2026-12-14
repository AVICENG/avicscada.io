# AVIC — единый протокол продолжения разработки

**Назначение:** исключить потерю контекста, повторную работу, смешение веток и противоречивые статусы между разговорами. Этот файл — обязательная точка входа перед любой задачей AVIC.

## 1. Источник истины и приоритеты

1. **Текущий код и CI на exact commit SHA** — единственное доказательство фактической реализации и прохождения проверок.
2. **`main`** — единственная интеграционная основа и место хранения общих архитектурных контрактов.
3. **Канонические документы в `main`** — Niagara reference, dependency graph, module catalog, architecture map, compliance matrix, decisions и work log.
4. **Профильная ветка** — источник изменений только для своей области; её код не считается принятым в продукт до интеграции в `main`.
5. **История разговоров и память** — подсказки для поиска, но не замена Git, исходным XML, коду или CI.

Если два документа расходятся, не выбирать удобную версию молча: зафиксировать конфликт, проверить commit history и исправить канонический документ.

## 2. Обязательная последовательность перед началом ЛЮБОЙ задачи

Нельзя начинать редактирование или предлагать пользователю повторно прислать материалы, пока не выполнены шаги:

1. Прочитать этот протокол, `docs/AVIC_PROJECT_STATE_RU.md`, `docs/AVIC_DECISIONS_RU.md` и последние записи `docs/AVIC_WORK_LOG_RU.md`.
2. Получить актуальный HEAD `main` и актуальный HEAD профильной ветки из GitHub. Не использовать SHA из старой записи как текущий.
3. Определить одну ветку-владельца задачи по `BRANCH_GOVERNANCE_RU.md`; проверить merge-base, diff и незавершённые PR. Не смешивать ветку документации, XML corpus и рабочую UI/Rust ветку.
4. Открыть единую Niagara 5 ↔ AVIC compliance matrix и найти соответствующую функциональную строку.
5. Проверить Niagara XML source, модульный каталог, dependency graph и архитектурную карту для затрагиваемого модуля и его прямых/транзитивных потребителей.
6. Проверить существующие исходники, тесты, последние CI и PR. Продолжать с уже сделанного; не создавать второй вариант уже существующего артефакта.
7. Только после этого менять код.

**Запрет на повторный запрос источника:** если пользователь ранее присылал XML, файл, схему или решение, сначала проверить Git, Library и историю доступных сообщений. Просить повторную отправку можно только после документированного результата поиска, показывающего, что оригинал недоступен. Нельзя объявлять ранее сделанный перенос невыполненным без проверки commit/tree.

## 3. Каноническая карта — не создавать параллельные реестры

Использовать существующие документы:

- `docs/AVIC_PROJECT_STATE_RU.md` — паспорт продукта, текущее состояние и задачи.
- `docs/AVIC_DECISIONS_RU.md` — неизменяемая история архитектурных решений и запретов.
- `docs/AVIC_WORK_LOG_RU.md` — последовательная хронология фактических изменений, SHA, тестов и следующих шагов.
- `docs/niagara-workbench/INDEX_RU.md` — главный индекс Niagara reference.
- `docs/niagara-workbench/NIAGARA_REFERENCE_RU.md` — функциональный разбор Niagara descriptors.
- `docs/niagara-workbench/NIAGARA_MODULE_DEPENDENCY_REGISTRY_RU.md` и `niagara-module-dependencies.json` — реестр модулей и направленный граф зависимостей.
- `docs/niagara-workbench/NIAGARA_DESCRIPTOR_CATALOG_RU.md` и `niagara-module-descriptor-catalog.json` — типы, агенты, moduleParts и permissions.
- `docs/niagara-workbench/NIAGARA_STATION_AND_PX_REFERENCE_RU.md` — обезличенный анализ реальной станции, Workbench state и PX pages.
- `docs/niagara-workbench/AVIC_ARCHITECTURE_MODULE_MAP_RU.md` — сквозные слои и владельцы модулей.
- `MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md` — единая функциональная матрица соответствия.

Не создавать альтернативный «главный» индекс, новый граф или вторую матрицу. Если необходим новый артефакт, он должен быть подключён к этому набору и иметь одного владельца.

## 4. Разделение веток

- `main`: общие контракты, принятые интеграции, паспорт, решения, журнал, общая матрица.
- `work/niagara-workbench-html5`: общая HTML5/JavaScript Workbench shell, Navigator, menus, workspace, Inspector.
- `work/niagara-drivers-network`: BACnet, Modbus, SNMP, CCN, discovery, network/device tree.
- `work/niagara-fbd-control`: points/signals, FBD/Wire Sheet, blocks, compiler/scheduler.
- `work/niagara-graphics-mnemoschemes`: graphics, SVG/HVAC library, page authoring, bindings.
- `work/niagara-history-alarms-schedules`: history, trends, alarms/events, schedules.
- `work/niagara-web-security-users`: Published Web, users, roles, permissions, sessions, licensing.
- `docs/niagara-workbench-reference`: документационные изменения; не считать её кодовой рабочей веткой.
- `reference/niagara-xml-corpus`: архив исходников/реестр происхождения XML; не считать её продуктовой веткой.

Никогда не переносить HEAD целой старой ветки в другую ветку без аудита. Интегрировать тематическими PR/cherry-pick после сравнения base/head. Не force-push и не закрывать ветки ради «наведения порядка».

## 5. Обязательная сквозная проверка каждого модуля

Для каждого изменения проверять всю цепочку:

`Niagara source/evidence → module/profile/dependencies → Rust owner/model/store/API → shared HTML5 Workbench route/editor → Published Runtime (если относится) → tests → CI exact SHA → compliance matrix`.

Проверять прямые и транзитивные зависимости, общие контракты и всех потребителей. Нельзя считать модуль законченным, если есть только XML, меню, иконка, mock/demo, frontend-only state или не подключённый Rust тип.

Продуктовая линия неизменна: **C protocol workers → Rust Core/Station Runtime → HTML5/JavaScript**. Python полностью исключён из продукта, UI, runtime, tests, scripts, dependencies и CI. Niagara 5 — функциональный ориентир, proprietary Java/JVM код не переносится.

## 6. Правила доказательности и readiness

- Каждый статус помечать как `IMPLEMENTED`, `PARTIAL`, `GAP`, `BLOCKED` или `NOT VERIFIED`.
- Для каждого `IMPLEMENTED` указывать реальные source files, tests, exact commit SHA и успешный CI/test result.
- `PASS` относится только к конкретному job/run и SHA; один зелёный job не означает, что весь PR или продукт прошёл CI.
- XML/reference, дизайн, меню, карточки, архитектурные планы и demo preview не дают readiness credit.
- Readiness % изменяется только после повторного аудита кода и тестов на актуальном HEAD. Не переносить проценты со старого baseline.
- В каждом отчёте показывать продукт целиком: **тело** (drivers/runtime/points/FBD/operations/deployment), **руки** (Workbench/editors/tools), **голова** (Published pages/login/users/RBAC/licensing), а также зависимости и незакрытые разрывы.

## 7. Защита от потери работы

После каждой завершённой задачи в одном логическом изменении обновить:
1. профильный код и тесты;
2. dependency/module map, если изменились контракты или зависимости;
3. compliance matrix — только доказанные изменения;
4. `AVIC_WORK_LOG_RU.md` — before/after SHA, список файлов, тесты/CI, ограничения, следующий шаг;
5. `AVIC_PROJECT_STATE_RU.md` — только если изменились приоритеты, ветки или важное текущее состояние.

Не переписывать историю и не удалять ранее зафиксированные решения. Если работа не закончена, записать точный checkpoint: ветка, SHA, что проверено, что изменено, ошибка/блокер и следующий конкретный шаг.

## 8. Обязательный формат начала следующего сеанса

Начинать не с вопроса пользователю и не с новой архитектурной фантазии. Сначала вывести себе и использовать такой checkpoint:

- Repository:
- Current main HEAD:
- Task owner branch + HEAD:
- Related open PRs:
- Canonical matrix row:
- Relevant Niagara modules + direct/transitive dependencies:
- Existing code/tests:
- Latest exact-SHA CI:
- Last work-log checkpoint:
- Next concrete action:

Если любое поле не проверено — пометить `NOT VERIFIED` и проверить. Не подменять отсутствие проверки догадкой.

## 9. Последняя проверка этого протокола

Протокол добавлен в `main` отдельным документальным изменением. При каждом следующем продолжении его актуальность подтверждается чтением GitHub, а не тем, что он находится в контексте разговора.
