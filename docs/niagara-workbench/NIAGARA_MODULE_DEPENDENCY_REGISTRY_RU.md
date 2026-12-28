# Niagara Module Dependency Registry — AVIC

**Версия:** initial evidence inventory, 2026-12-13  
**Source of module analysis:** [NIAGARA_REFERENCE_RU.md](./NIAGARA_REFERENCE_RU.md)  
**AVIC target map:** [AVIC_ARCHITECTURE_MODULE_MAP_RU.md](./AVIC_ARCHITECTURE_MODULE_MAP_RU.md)

## 1. Правила достоверности

Реестр разделяет подтверждённые XML-рёбра, списки зависимостей, восстановленные из ранее присланных пользователем XML, и частичные сводки из NIAGARA_REFERENCE. Полный Niagara descriptor archive ещё не собран, поэтому граф пока не объявляется полным. На текущем этапе сохранено 5 raw XML в репозитории, восстановлено 13 полных списков зависимостей из предыдущих сообщений, ещё 8 списков остаются частичными. Поэтому:
- `XML DECLARED` ставится ребру только когда в доступном исходном descriptor явно указан dependency.
- `AVIC TARGET` — целевая связь подсистем AVIC из архитектурной карты; она не выдаётся за Niagara dependency.
- `UNKNOWN / NOT NORMALIZED` — исходный descriptor или dependency edge пока нельзя подтвердить.
- Типы, moduleParts, agents/on и permissions отмечаются как extracted только там, где соответствующие поля реально присутствуют в разборе.
- Нельзя автоматически превращать module name, profile suffix или общую функциональную близость в dependency.
- Каждый edge должен иметь source module, target module, relation, exact source evidence (строка/фрагмент/файл), evidence class, status.

## 2. Реестр модулей

| Niagara module/profile | Functional area | AVIC target owner | XML dependency edges | Metadata completeness |
|---|---|---|---|---|
| `bajaScript-ux` | UX/script boundary | HTML5 Workbench / Rust policy boundary | UNKNOWN — normalize from descriptor | Partial reference |
| `basicDriver-rt` | Legacy driver framework | Legacy analysis only; not AVIC runtime base | UNKNOWN — normalize from descriptor | Partial reference |
| `bajaux-rt` | Object reference/view target | Rust model/API + HTML adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `bajaux-ux` | Shared UX integration | HTML5 Workbench shell | UNKNOWN — normalize from descriptor | Partial reference |
| `baseRtsp-rt` | RTSP media boundary | C worker / Rust adapter only if product scope requires | UNKNOWN — normalize from descriptor | Partial reference |
| `bajaui-wb` | Workbench UI framework | HTML5/JavaScript Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `tagdictionary-rt` | Tag dictionary service | Rust Station Services | UNKNOWN — normalize from descriptor | Partial reference |
| `template-rt` | Template service | Rust Core | UNKNOWN — normalize from descriptor | Partial reference |
| `template-wb` | Template Workbench | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `tagdictionary-wb` | Tag Dictionary manager | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `systemMonitor-wb` | System Monitor view | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `systemMonitor-rt` | System Monitor service | Rust Station Services | UNKNOWN — normalize from descriptor | Partial reference |
| `boxAnalyzer-rt` | Session/channel diagnostics | Rust diagnostics | UNKNOWN — normalize from descriptor | Partial reference |
| `boxAnalyzer-wb` | BOX Analyzer view | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `box-rt` | Session transport/host gateway | Rust host transport boundary | UNKNOWN — normalize from descriptor | Partial reference |
| `systemDb-rt` | System database | Rust persistence boundary | UNKNOWN — normalize from descriptor | Partial reference |
| `systemIndex-rt` | System index | Rust indexing/search services | UNKNOWN — normalize from descriptor | Partial reference |
| `smartTableHx-wb` | Smart Table UI | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `queryTable-wb` | Query Table UI | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `search-ux` | Search UX | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `search-rt` | Search service | Rust Station Services | UNKNOWN — normalize from descriptor | Partial reference |
| `raster-wb` | Raster assets UI | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `search-wb` | Workbench search integration | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnet-ux` / `bacnet-wb` | BACnet UX/Workbench | Drivers branch + shared shell | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnetUtil-rt` | BACnet utilities | C BACnet worker + Rust adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnetAlarmRouter-rt` | BACnet alarm routing | Rust alarm service + drivers adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnet-rt` | BACnet core runtime | C BACnet worker + Rust Station Runtime | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnetOws-rt` | BACnet OWS runtime | C worker / Rust adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnetOws-ux` | BACnet OWS UX | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnetOws-wb` | BACnet OWS Workbench | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnetAws-rt` | BACnet AWS runtime | C worker / Rust adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `bacnetMigrator-wb` | BACnet migration UI | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `ccn-rt` | CCN protocol | C CCN worker + Rust adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `serial-rt` | Serial port service | Rust Supervisor port lease + C I/O | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusCore-rt` | Modbus client/server core | Rust-only Modbus Station Runtime (no C worker) | UNKNOWN — normalize from descriptor | Partial reference |
| `snmp-rt` | SNMP runtime/agent | C SNMP worker + Rust adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `snmp-wb` | SNMP managers | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `snmpMigrator-wb` | SNMP migration | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusTcp-wb` | Modbus TCP/gateway managers | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusTcpSlave-wb` | Modbus TCP slave manager | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusTcpSlave-rt` | Modbus TCP slave runtime | Rust-only Modbus driver + Host adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusTcpSlaveMigrator-wb` | Modbus TCP slave migration | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusTcp-rt` | Modbus TCP transport | Rust-only Modbus driver + Host adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusSlave-rt` | Modbus slave profile | Rust-only Modbus driver + Host adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusSlave-wb` | Modbus slave UI | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusCore-wb` | Modbus core manager | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |
| `modbusAsync-rt` | Modbus async driver profile | Rust-only Modbus driver + Host adapter | UNKNOWN — normalize from descriptor | Partial reference |
| `batchJob-rt` | Batch job service | Rust Station Services | UNKNOWN — normalize from descriptor | Partial reference |
| `batchJob-wb` | Batch jobs UI | HTML5 Workbench | UNKNOWN — normalize from descriptor | Partial reference |

## 3. Нормализованный граф Niagara XML

Машиночитаемый реестр: [niagara-module-dependencies.json](./niagara-module-dependencies.json). В нём сейчас **26 descriptor records, 383 directed edges, 98 graph nodes**. Из descriptor records: 5 проверяются непосредственно против сохранённых raw XML, 13 содержат полные списки, восстановленные из прежних пользовательских XML-сообщений, и 8 имеют только частичный список из reference analysis.

Raw XML, извлечённые из Library, сохранены в [source-descriptors](./source-descriptors/README_RU.md): `bacnet-rt`, `bacnet-ux`, `bacnet-wb`, `baja` и `bajaui-wb`. Validator сверяет module ID, runtime profile, полный ordered dependency list и moduleParts с raw XML. Для recovered lists provenance и timestamp записаны в JSON; они не выдаются за архив исходных XML.

Рёбра направлены от потребляющего модуля к требуемому: `source module → dependency target`. Наличие target node не означает, что его собственный descriptor уже извлечён. Узлы без descriptor помечены `referenced_only`.

## 4. AVIC target dependency map (not Niagara XML edges)

Следующие связи — целевые AVIC contracts, подтверждаемые архитектурной картой, а не автоматически перенесённые из Niagara XML:

- C Worker → Rust Driver Adapter → Canonical Station Model / Point Runtime.
- Rust Supervisor → C Worker lifecycle, identity, leases, generation fencing, restart/reap.
- Canonical Station Model → Navigator Tree / Property Inspector.
- Point/Signal Runtime ↔ FBD compiler/scheduler.
- Point/Signal Runtime → History/Trends and Alarm/Event services.
- Page Model → typed Binding Resolver → Page validation/compiler → immutable Page Bundle.
- Page Bundle → Deployment Manager → Station Presentation Runtime → authenticated browser session.
- Security/RBAC → page access, point reads, commands, alarm acknowledgement, history and schedule operations.
- Workbench UI → versioned Rust APIs; no direct UI-to-worker protocol connection.

## 5. Dependency edge ledger

Полные и частичные рёбра хранятся в JSON. Для новых рёбер обязательно указывать source evidence и класс доказательства. Удаление уже зарегистрированного ребра блокируется CI без явной записи в `approvedEdgeRemovals` с ADR и причиной:

| Source module | Target module | Relation | Evidence class | Exact evidence | Status |
|---|---|---|---|---|---|
| — | — | — | XML DECLARED | raw descriptor path + exact dependency fragment | Pending source normalization |

## 6. Definition of Done для каждого модуля

- [ ] Descriptor source сохранён или его отсутствие явно задокументировано.
- [ ] Module ID, profile, vendor/version, types зарегистрированы.
- [ ] moduleParts, dependencies, agents/on и permissions извлечены отдельно; отсутствующие поля отмечены UNKNOWN, а не выдуманы.
- [ ] Каждый XML dependency оформлен как направленное ребро с точным evidence.
- [ ] AVIC target owner, branch, API/data contracts назначены.
- [ ] Реальные source files и tests указаны.
- [ ] CI/test run на exact SHA записан; readiness пересчитан только по подтверждённым результатам.
- [ ] Изменение не нарушает соседние модули, общую Workbench shell и end-user presentation.

## 7. Текущий статус реестра

**Initial normalized graph — partial coverage.** В графе есть 383 зарегистрированных направленных ребра от 26 descriptor records и 98 узлов. 5 descriptor records имеют raw XML в репозитории и машинную сверку в CI; 13 полных списков recovered из прежних пользовательских сообщений; 8 списков остаются частичными и явно помечены `dependenciesComplete: false`. Полнота всех 48+ Niagara профилей ещё не достигнута.

Следующий этап — восстановить и сохранить raw XML для оставшихся профилей из ранее предоставленных материалов, в первую очередь Workbench/Graphics, Modbus, SNMP, BACnet OWS/AWS, History/Alarm/Schedule и Niagara core. Частичные списки расширять только по источнику, не превращать summary в complete.

## 8. Структурированный каталог типов и прав

Помимо графа зависимостей создан отдельный [NIAGARA_DESCRIPTOR_CATALOG_RU.md](./NIAGARA_DESCRIPTOR_CATALOG_RU.md) и JSON [niagara-module-descriptor-catalog.json](./niagara-module-descriptor-catalog.json). Для пяти сохранённых raw XML извлечены **867 типов**, **131 agent mapping**, **15 permission profiles** и **147 Java permission entries**; отдельно сохранены два modulePart в `bacnet-rt` и NRE installation requirement `nre-core-*` в `baja`. Каталог хранит имена/классы типов, `agent/on` mappings, требуемые permissions, профили прав, moduleParts, installation requirements и Git blob SHA исходника.

`baja` содержит исходную строку `name="<<ALL FILES>>"` в FilePermission, из-за чего исходный XML не является well-formed. Исходник оставлен неизменным; catalog помечает `recovery-required`, а CI отдельно проверяет его известное исключение и сравнивает все извлечённые типы/agent mappings/permissions/NRE требования. Это описание Niagara reference, не доказательство готовности AVIC.
