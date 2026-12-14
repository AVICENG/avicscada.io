# AVIC — журнал принятых решений

**Назначение:** сохранять решения, которые нельзя терять при переходе между разговорами и ветками. Новые решения добавлять сверху с датой и основанием. Изменять действующее решение можно только отдельной записью, не стирать историю.

## Активные решения (актуально на 2026-12-13)

### ADR-AVIC-001 — Целевая архитектура C → Rust → HTML5
- **Решение:** C workers выполняют протокольный I/O; Rust владеет моделью, runtime, инженерной логикой и orchestration; HTML5/JavaScript — UI.
- **Запрет:** не возвращать Python в продукт, UI, runtime, tests, scripts, dependencies или CI.
- **Последствие:** старый Python Workbench/tree не мигрировать; заменять новой HTML5/JS реализацией и удалять остатки при проверках.

### ADR-AVIC-002 — Rust ownership
Rust owns canonical engineering model, Station Runtime, FBD type system/compiler/scheduler, Point/Signal Runtime, validation, artifact building, commands, quality, alarms/runtime acquisition, deployment/runtime coordination, tree, pages/bindings, AI integration entry points.
C workers не владеют station disk/WAL/history/canonical model. Rust Supervisor — единственный владелец worker process lifecycle, fencing, restart/reap и port leases.

### ADR-AVIC-003 — Niagara 5 как функциональный эталон
- Сверять AVIC с Niagara 5 / Tridium; также учитывать Trend, Siemens, Honeywell, CODESYS, Schneider и Saia при сравнении.
- Не переносить proprietary Java/JVM implementation. XML доказывает только явно объявленные metadata/types/dependencies/hooks/permissions.
- Каждая функциональная область должна иметь запись в единой Niagara 5 ↔ AVIC compliance matrix.

### ADR-AVIC-004 — Workbench и End-user Presentation раздельны
- Инженерный Workbench: верхнее меню, resizable Navigator tree слева, shared workspace по центру, Inspector/Property Sheet снизу, RU/EN, контекстные меню.
- End-user Presentation: обычный браузер, login/session, published pages/mnemoschemes, реальные bindings, разрешённые commands, alarms, trends/history/schedules.
- Не считать экран редактора страниц готовым пользовательским web runtime.
- Один station/page artifact contract для PC и JACE-class controller; engineering Workbench не требуется на controller.

### ADR-AVIC-005 — Единая модульная оболочка
Модули подключаются к общей оболочке и общим компонентам Navigator, Workspace, Inspector, Property Sheet, menus, tables, dialogs, jobs и Security Core. Не создавать независимые оболочки для каждого драйвера/редактора. Новые SVG и FBD blocks должны быть расширяемыми библиотеками без переписывания ядра.

### ADR-AVIC-006 — Реестр зависимостей и доказательства
Для каждого Niagara module фиксировать профиль, типы, явные зависимости, agents/on, permissions, AVIC owner, контракты, code/test evidence и readiness. Явные XML dependencies — отдельные directed edges с цитируемым source evidence. Целевые AVIC зависимости отмечать отдельно от Niagara XML edges. Unknown не заполнять догадкой.

### ADR-AVIC-007 — Readiness только по доказательствам
Готовность оценивается по фактическому коду и успешно выполненным тестам на точном SHA. Не засчитывать планы, схемы, меню, каталоги, test source без запуска, draft PR и непроверенный branch code. Разделять PASS / FAIL / NOT RUN.

### ADR-AVIC-008 — Безопасность и лицензирование
- Runtime защищён; нет постоянного master/developer backdoor.
- Offline Host-ID signed license, привязка к одной установке/Host ID, revocation, Free 30 / Basic 100 / point packs; point count учитывает активные функции.
- SecretStore AES-256-GCM, RBAC/password levels, CSRF gateway, break-glass с контролем.
- BACnet clock sync только при явном разрешении.
- SQL detours не подменяют целевую архитектуру.

### ADR-AVIC-009 — Протокольные приоритеты
Первые приоритеты: BACnet/IP и Modbus TCP, параллельно не терять BACnet MS/TP и Modbus RTU с реальным RS-485 port ownership. Далее SNMP/CCN и другие зарегистрированные протоколы. Все protocol workers — C; Rust Supervisor владеет lifecycle/lease.

### ADR-AVIC-010 — Интеграция веток
`main` — интеграционная основа. Профильные ветки не сливать целиком без аудита merge-base/diff. Тематические PR/cherry-pick; никаких force-push для выравнивания. Общие контракты и реестры должны обновляться согласованно.

## Правило изменения решений
Любое противоречащее изменение должно включать: старое решение, новое решение, причину, затронутые модули/ветки, миграционный план и тесты. Молчаливое изменение архитектуры запрещено.
### ADR-AVIC-011 — Niagara dependency registry is a protected architecture contract
- `docs/niagara-workbench/niagara-module-dependencies.json` is the machine-readable source for normalized Niagara module dependency edges.
- Each descriptor must declare provenance (`raw_xml`, `conversation_recovered` or `reference_summary`), runtime profile, ordered dependencies and completeness status. Partial summaries must never be treated as complete descriptors.
- Raw XML archived in `source-descriptors/` is parsed in CI; module ID, runtime profile, dependency order and moduleParts must match the registry exactly.
- Every referenced dependency must exist as a graph node. A node without its own descriptor remains `referenced_only` until its source descriptor is ingested.
- CI blocks accidental deletion of a registered dependency edge or descriptor. Intentional removal requires an explicit approved removal record with an ADR identifier and reason.
- Niagara XML edges and AVIC target-architecture relationships are separate graph layers; never infer an XML edge from functional similarity or an AVIC design choice.


### ADR-AVIC-012 — XML-driven implementation and mandatory cross-layer verification
- Niagara source descriptors, station object-graph evidence and PX/UI descriptors are the functional implementation roadmap for AVIC. They are not passive reference material.
- Every descriptor/profile must map to: (1) Niagara-declared types, dependencies, agents/hooks and permissions; (2) an AVIC Rust-owned domain/service/API contract or an explicit documented non-applicable decision; (3) the shared HTML5 Workbench editor/tree/menu/inspector route; and, where applicable, (4) the separate Published Runtime/operator experience.
- Implementation order is contract-first: extract source evidence → record provenance/completeness → define Rust model and persistence/API/security ownership → connect the shared HTML UI → add integration and acceptance tests.
- A UI menu item, icon, module card, mock, simulator-only path, data structure without persistence, or unconnected Rust type is not an implemented Niagara capability.
- Each change must update the Niagara ↔ AVIC traceability record with exact source descriptor/path and hash, Rust files/API, UI files/routes, tests, exact commit SHA and CI run URLs. Missing links remain GAP / NOT IMPLEMENTED.
- Rust owns canonical station/project model, services, pages/bindings, FBD, points/signals, operational services and authorization. C workers own protocol I/O only. HTML/JavaScript is the engineering and operator presentation layer. Python remains excluded.
- Verification must test the whole path where applicable: source object/descriptor → Rust persisted model → typed API/tree projection → shared Workbench editor → Station Runtime or Published Runtime → authorization and acceptance. Separate operator pages from Workbench navigation.
- Never raise Niagara readiness based on XML inventory or design. Only verified code, integrated behavior and successful tests on the exact commit count. Record PASS / FAIL / NOT RUN and Linux/Windows coverage separately.
