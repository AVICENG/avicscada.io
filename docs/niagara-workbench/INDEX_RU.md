# AVIC Niagara 5 Workbench Reference — реестр документации

> **Обязательная стартовая точка:** [AVIC_SESSION_CONTROL_RU.md](../AVIC_SESSION_CONTROL_RU.md) — единый протокол продолжения, проверки веток/коммитов, зависимостей, кода, PR и CI. Не создавайте параллельные реестры и не повторяйте перенос уже сохранённых материалов.


**Назначение:** единый указатель на все Niagara XML-дескрипторы, присланные в ходе проектирования AVIC Workbench, и на их проверенную интерпретацию.

## Главная точка входа проекта

- [AVIC_PROJECT_STATE_RU.md](../AVIC_PROJECT_STATE_RU.md) — обязательный паспорт: архитектура, текущее состояние, приоритеты и стартовая/завершающая процедура каждого сеанса.
- [AVIC_DECISIONS_RU.md](../AVIC_DECISIONS_RU.md) — журнал решений и архитектурных запретов.
- [AVIC_WORK_LOG_RU.md](../AVIC_WORK_LOG_RU.md) — хронология изменений, commit SHA, тесты и следующие действия.
- [NIAGARA_MODULE_DEPENDENCY_REGISTRY_RU.md](./NIAGARA_MODULE_DEPENDENCY_REGISTRY_RU.md) — реестр модулей, provenance и правила полноты зависимостей.
- [niagara-module-dependencies.json](./niagara-module-dependencies.json) — машиночитаемый граф Niagara: descriptor records, directed dependency edges и nodes.
- [NIAGARA_DESCRIPTOR_CATALOG_RU.md](./NIAGARA_DESCRIPTOR_CATALOG_RU.md) — типы, agent mappings, moduleParts, permission profiles и NRE installation requirements из raw XML.
- [NIAGARA_STATION_AND_PX_REFERENCE_RU.md](./NIAGARA_STATION_AND_PX_REFERENCE_RU.md) — обезличенный разбор реального station BOG, дерева сервисов/драйверов, Workbench profiles и PX страниц из архива tridium.zip.
- [niagara-module-descriptor-catalog.json](./niagara-module-descriptor-catalog.json) — полный структурированный инвентарь пяти сохранённых XML descriptors.
- [source-descriptors](./source-descriptors/README_RU.md) — сохранённые raw XML descriptors и их происхождение.

## Канонический источник

- Архитектурная схема всех модулей Niagara → AVIC: [AVIC_ARCHITECTURE_MODULE_MAP_RU.md](./AVIC_ARCHITECTURE_MODULE_MAP_RU.md).

- Полный разбор модулей и соответствий Niagara → AVIC: [NIAGARA_REFERENCE_RU.md](./NIAGARA_REFERENCE_RU.md).
- Рабочая HTML5-реализация и браузерные проверки находятся в ветке `work/niagara-workbench-html5`, каталог: `web/engineering-tree/`.
- Реестр модулей в интерфейсе: 50 карточек, три группы. Карточки — навигация по интеграционным контрактам, а не заявление, что каждый backend/editor уже реализован.

## Принципы, обязательные для каждого нового XML

1. Сохранять оригинальное имя модуля, версию, профиль (rt/ux/wb/doc), типы, moduleParts, dependencies, agents/on и permissions.
2. Разделять Runtime, UX, Workbench и documentation profiles. Документационный профиль не создаёт вторую реализацию или отдельную карточку.
3. XML доказывает только объявленные типы, зависимости и точки привязки. Он не доказывает алгоритм, точный экран, сетевой контракт, права записи или готовность AVIC.
4. Не считать зависимость доказательством встроенной функции.
5. Не переносить proprietary Java/JVM код. Niagara 5 — функциональный ориентир; AVIC реализуется как C protocol workers → Rust Core/Station Runtime → HTML5/JavaScript Workbench.
6. Python не входит в продукт, UI, runtime, тесты, scripts, dependencies или CI.
7. Не создавать параллельные оболочки драйверов: все модули используют общий Navigator, Workspace, Inspector, Property Sheet, menus, tables, dialogs, jobs и Security Core.
8. Readiness отмечается только по проверенному коду и тестам. Описанный контракт или карточка каталога не равны реализации.

## Зарегистрированные разделы Workbench

### Инженерная основа и общие сервисы
- Niagara Platform Foundation / Baja
- BajaScript UX boundary
- Niagara UI Framework / Bajaui
- Bajaux Runtime и UX
- RTSP Basic Support
- Query / Data Explorer, BQL, Query Table, Smart Table
- Raster Images
- Search Runtime / UX / Workbench
- System Database, System Index, System Monitor
- Tag Dictionary, Templates
- Legacy Basic Driver Framework (только анализ устаревшей зависимости; не использовать как AVIC runtime base)
- Serial Port Service
- BOX Gateway и BOX Analyzer
- Batch Jobs Runtime и Workbench

### Станция и инженерные редакторы
- Navigator Tree, Property Sheet, Inspector, Palette
- Networks & Drivers
- BACnet Core, BACnet Utilities, BACnet OWS, BACnet AWS, BACnet Alarm Router, BACnet Migration
- Modbus Core, Async, TCP, Slave, TCP Slave, TCP Gateway, migration profiles
- SNMP Runtime, Workbench managers, Agent, Traps, MIB, Export, Migration
- CCN
- Points / Runtime, FBD / Wire Sheet, Program Editor
- Graphics / Mnemoschemes (PX functional mapping)
- Trends / History, Schedules, Alarms / Events

### Эксплуатация и администрирование
- Users / Roles / Security
- Licensing
- Deployment
- AI Assistant integration boundary

## Niagara-дескрипторы и рабочие разборы

Полный документ ниже содержит отдельные разделы по каждому модулю, включая точные объявленные типы и ограничения доказательств. Новые XML добавляются туда, затем обновляется этот индекс и соответствующая карточка/маршрут Workbench без дублирования профилей.

## Ветка и продвижение

Подробная карта профильных подветок, направление синхронизации и безопасный порядок интеграции: [BRANCH_GOVERNANCE_RU.md](./BRANCH_GOVERNANCE_RU.md).

- Документационная подветка: `docs/niagara-workbench-reference`.
- Главная ветка: `main` (документы переносятся отдельным PR; UI-ветка с тысячами посторонних commits не сливается целиком).
- UI-разработка: `work/niagara-workbench-html5`.
- Нельзя объявлять документ закреплённым в `main`, пока merge PR не подтверждён GitHub.

## Связанные карточки каталога (50)

| Группа | Модуль |
|---|---|
| Foundation | baja-core, bajascript-ux, bajaui-wb, bajaux-rt, bajaux-ux, base-rtsp |
| Workbench shell | nav, properties, inspector, palette |
| Data & Search | query, bql, query-table, smart-table, raster, search |
| System services | system-db, system-index, system-monitor, tag-dictionary, templates, serial, batch-jobs, box-analyzer |
| Legacy boundary | basic-driver-legacy |
| Networks | network, bacnet-core, bacnet-util, bacnet-alarm-router, bacnet-ows, bacnet-aws, bacnet-migrator, ccn, modbus-tcp, modbus-slave, modbus-core, modbus-tcp-slave, modbus-tcp-slave-migrator, snmp |
| Station editors | points, fbd, program, graphics, history, schedules, alarms |
| Administration | security, licensing, deployment, ai |

