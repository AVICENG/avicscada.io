# Архитектурная карта AVIC — Niagara 5 → AVIC

**Статус документа:** целевая архитектурная раскладка модулей и функциональных контрактов. Это не отчёт о готовности реализации. Наличие Niagara XML подтверждает только описанные в реестре типы/профили/зависимости; готовность AVIC подтверждается отдельно кодом и тестами.

## 1. Сквозная архитектура

```mermaid
flowchart TB
  subgraph FIELD["Полевой уровень"]
    DEV["BACnet / Modbus / SNMP / CCN устройства"]
    IO["C protocol workers\nBACnet · Modbus · SNMP · CCN\nизолированный I/O, без владения моделью станции"]
    DEV <--> IO
  end

  subgraph CORE["AVIC Rust Core — единственный владелец инженерной модели"]
    SUP["Rust Supervisor\nprocess lifecycle · leases · fencing · restart"]
    ADAPTER["Driver adapters / protocol contracts"]
    MODEL["Canonical Station Model\nProject · Station · Network · Device · Point"]
    POINT["Point / Signal Runtime"]
    FBD["FBD type system · compiler · scheduler"]
    SERVICES["Station Services\nJobs · Search · Query · Tags · Templates · Diagnostics"]
    OPS["Operational Services\nHistory · Trends · Alarms · Events · Schedules"]
    SECURITY["Security Core\nUsers · Roles · Permissions · Sessions"]
    LICENSE["Licensing · Host binding · Entitlements"]
    PAGES["Page Model · Binding Resolver · Publish Service"]
    PRESENT["Station Presentation Runtime · Web Delivery · User Sessions"]
    DEPLOY["Artifact Builder · Deployment Manager"]
    AI["AI Gateway\ncontrolled engineering actions"]
    SUP --> IO
    IO <--> ADAPTER
    ADAPTER <--> MODEL
    MODEL <--> POINT
    POINT <--> FBD
    MODEL <--> SERVICES
    POINT <--> OPS
    MODEL <--> SECURITY
    SECURITY <--> LICENSE
    MODEL <--> PAGES
    PAGES --> PRESENT
    PRESENT <--> POINT
    MODEL --> DEPLOY
    MODEL <--> AI
  end

  subgraph UI["HTML5 / JavaScript Workbench — инженерная оболочка"]
    SHELL["Workbench Shell\nTop Menu · Toolbar · RU/EN"]
    TREE["Navigator Tree"]
    WS["Shared Workspace / Editors"]
    INSPECT["Inspector · Property Sheet"]
    MENUS["Context menus · dialogs · jobs"]
    SHELL --> TREE
    SHELL --> WS
    SHELL --> INSPECT
    TREE <--> WS
    WS <--> INSPECT
    MENUS <--> TREE
    MENUS <--> WS
  end

  subgraph ENDUSER["AVIC Web Presentation — конечный пользователь"]
    PORTAL["Browser / Tablet / Phone · User Login"]
    PUBPAGES["Published Station Pages"]
    MIMIC["HVAC / Equipment Mimics"]
    CONTROLS["Authorized Setpoints / Commands"]
    ALARMVIEW["Alarms · Events"]
    TRENDVIEW["Trends · History · Schedules"]
    PORTAL --> PUBPAGES
    PUBPAGES --> MIMIC
    PUBPAGES --> CONTROLS
    PUBPAGES --> ALARMVIEW
    PUBPAGES --> TRENDVIEW
  end

  subgraph EDITORS["Инженерные модули Workbench"]
    NETUI["Networks & Drivers"]
    FBDUI["Points · FBD / Wire Sheet · Program"]
    GRAPHUI["Graphics · Mnemoschemes · SVG"]
    OPSUI["History · Trends · Alarms · Schedules"]
    ADMINUI["Users · Roles · Licensing · Deployment"]
    DATAUI["Query · Search · Tables · Tags · Templates"]
    PAGEUI["Page Editor · SVG/HVAC Library · Typed Bindings"]
  end

  IO -->|"telemetry / command contract"| CORE
  CORE <-->|"typed APIs / station artifacts"| UI
  WS --> EDITORS
  PAGEUI --> PAGES
  PRESENT <-->|"authorized page data / commands"| ENDUSER
  EDITORS <--> CORE
  TREE -->|"Project → Station → Network → Driver → Device → Points"| MODEL
```

## 2. Раскладка модулей Niagara по слоям AVIC

### A. Protocol I/O — C Workers
В AVIC это изолированные C-процессы, которыми управляет Rust Supervisor. C worker выполняет протокольный обмен; инженерная модель, persistence, FBD, WAL и команды принадлежат Rust.

| Niagara reference modules | Место в AVIC | Ветка-владелец |
|---|---|---|
| `bacnet-rt`, `bacnetUtil-rt`, `bacnet-ux` | BACnet stack contracts, network/link layers, services, discovery и инструменты диагностики; AVIC protocol I/O — C worker | `work/niagara-drivers-network` |
| `bacnetOws-rt/ux/wb`, `bacnetAws-rt`, `bacnetMigrator-wb`, `bacnetAlarmRouter-rt` | OWS/AWS workflows, migration, alarm routing; не объединять разные профили в один runtime | `work/niagara-drivers-network` + alarm views в operations |
| `modbusCore-rt/wb`, `modbusAsync-rt`, `modbusTcp-rt/wb`, `modbusSlave-rt/wb`, `modbusTcpSlave-rt/wb`, `modbusTcpSlaveMigrator-wb` | Modbus client/server/gateway/TCP/slave families; раздельные роли и transport contracts, реализация протокола и Station runtime — только Rust, без Modbus C worker | `work/modbus-rust-niagara-single-line-2026-12-27` |
| `snmp-rt/wb`, `snmpMigrator-wb` | SNMP polling/agent/traps/MIB/export/migration boundaries | `work/niagara-drivers-network` |
| `ccn-rt` | CCN network/device/point integration boundary | `work/niagara-drivers-network` |
| `serial` (Workbench service card) | Serial configuration UI; физическое владение портом/lease — Rust Supervisor, I/O — C worker | Drivers branch + shared shell |

### B. Rust Core / Station Runtime
Это целевой слой AVIC, который владеет состоянием и исполнением. Niagara modules ниже являются функциональными ориентирами, а не Java-кодом для переноса.

| Niagara reference modules / functional area | Rust responsibility in AVIC | Ветка-владелец |
|---|---|---|
| `bajaux-rt`, `bajaux-ux`, `bajaui-wb`, `bajaScript-ux` | API boundary и UX reference; canonical model, commands, state и validation реализуются в Rust, UI — HTML/JS | Workbench shell + Rust foundation |
| `tagdictionary-rt/wb` | Tag Dictionary service, typed tags, search/index integration | Rust Station Services; UI shell |
| `template-rt/wb` | Reusable station/point/graphics/FBD templates, versioned template service | Rust Core + graphics/FBD branches |
| `systemDb-rt`, `systemIndex-rt`, `systemMonitor-rt/wb` | System data/index/health services, bounded diagnostics and monitoring | Rust Core foundation |
| `box-rt`, `boxAnalyzer-rt/wb` | BOX integration boundary and diagnostics; bounded/redacted health data | Rust Core + drivers |
| `batchJob-rt/wb` | Batch Job service: job prototypes, stages, execution, logs, retention | Rust Station Services |
| `search-rt/ux/wb`, `queryTable-wb`, `smartTableHx-wb`, `raster-wb` | Search/query/table/image services and UI adapters; no hidden Java runtime dependency | Rust Station Services + HTML UI |
| Points / Signals | Canonical point model, value/status/facets, subscriptions, command/write authorization | Rust Station Runtime |
| FBD / Program | Type system, compiler, scheduler, block execution and program lifecycle | `work/niagara-fbd-control` |
| History / Trends | Durable history, retention, query API, trend views | `work/niagara-history-alarms-schedules` |
| Alarms / Events | Alarm state machine, routing, acknowledgement, event journal and permissions | `work/niagara-history-alarms-schedules` |
| Schedules | Schedule model, calendar/timezone, execution and override semantics | `work/niagara-history-alarms-schedules` |
| Security / Users / Roles | Authentication, RBAC, object/category permissions, sessions and audit | `work/niagara-web-security-users` |
| Licensing | Offline Host-ID license, entitlements and point accounting | `work/niagara-web-security-users` + Rust Core |
| Deployment | Station artifacts, target capability, deployment coordination and runtime parity | Rust Core + shared shell |
| AI integration | Rust AI Gateway, scoped context, read-only default, explicit confirmation for writes | Rust Core + shared shell |

### C. HTML5 / JavaScript Workbench
Одна оболочка; модули не создают собственные независимые Workbench.

| Niagara reference / AVIC module | UI component | Ветка-владелец |
|---|---|---|
| `bajaui-wb`, `bajaux-ux`, `bajaScript-ux` | UI framework reference; AVIC HTML5 shell, component lifecycle and typed API clients | `work/niagara-workbench-html5` |
| Navigator / Properties / Inspector / Palette | Resizable left tree, center workspace, bottom Inspector/Property Sheet, drag/drop palette | `work/niagara-workbench-html5` |
| Network / BACnet / Modbus / SNMP / CCN | Network tree, device managers, discovery, point managers, diagnostics | `work/niagara-drivers-network` |
| Points / FBD / Program | Point browser, FBD Wire Sheet, block palette, properties and validation | `work/niagara-fbd-control` |
| Graphics / Mnemoschemes | SVG/HVAC library, page editor, bindings, templates, runtime view | `work/niagara-graphics-mnemoschemes` |
| End-user Presentation Runtime | Published page delivery, browser sessions, responsive rendering, navigation and typed bindings | Rust Core + `work/niagara-graphics-mnemoschemes` + `work/niagara-web-security-users` |
| History / Trends / Alarms / Schedules | Trend charts, alarm console, event history, schedule editor | `work/niagara-history-alarms-schedules` |
| Users / Roles / Licensing / Deployment | Login, user/role administration, permission editor, license and deployment views | `work/niagara-web-security-users` |
| Query / Search / Tables / Tags / Templates / Jobs | Shared data explorer, result tables, search, tag/template browser, job queue/logs | `work/niagara-workbench-html5` + relevant service owner |

## 3. Полный перечень XML-профилей из текущего реестра

Уникальные заголовки Niagara в `NIAGARA_REFERENCE_RU.md` (повтор `search-wb` учитывается один раз):

```text
bajaScript-ux
basicDriver-rt
bajaux-rt
bajaux-ux
baseRtsp-rt
bajaui-wb
tagdictionary-rt
template-rt
template-wb
tagdictionary-wb
systemMonitor-wb
systemMonitor-rt
boxAnalyzer-rt
boxAnalyzer-wb
box-rt
systemDb-rt
systemIndex-rt
smartTableHx-wb
queryTable-wb
search-ux
search-rt
raster-wb
search-wb
bacnet-ux
bacnetUtil-rt
bacnetAlarmRouter-rt
bacnet-rt
bacnetOws-rt
bacnetOws-ux
bacnetOws-wb
bacnetAws-rt
bacnetMigrator-wb
ccn-rt
modbusCore-rt
snmp-rt
snmp-wb
snmpMigrator-wb
modbusTcp-wb
modbusTcpSlave-wb
modbusTcpSlave-rt
modbusTcpSlaveMigrator-wb
modbusTcp-rt
modbusSlave-rt
modbusSlave-wb
modbusCore-wb
modbusAsync-rt
batchJob-rt
batchJob-wb
```

## 4. Каталог Workbench — 50 функциональных карточек

| Группа | Карточки |
|---|---|
| Foundation | `baja-core`, `bajascript-ux`, `bajaui-wb`, `bajaux-rt`, `bajaux-ux`, `base-rtsp` |
| Workbench shell | `nav`, `properties`, `inspector`, `palette` |
| Data & Search | `query`, `bql`, `query-table`, `smart-table`, `raster`, `search` |
| System services | `system-db`, `system-index`, `system-monitor`, `tag-dictionary`, `templates`, `serial`, `batch-jobs`, `box-analyzer` |
| Legacy boundary | `basic-driver-legacy` (только анализ зависимости; не основа AVIC) |
| Networks | `network`, `bacnet-core`, `bacnet-util`, `bacnet-alarm-router`, `bacnet-ows`, `bacnet-aws`, `bacnet-migrator`, `ccn`, `modbus-tcp`, `modbus-slave`, `modbus-core`, `modbus-tcp-slave`, `modbus-tcp-slave-migrator`, `snmp` |
| Station editors | `points`, `fbd`, `program`, `graphics`, `history`, `schedules`, `alarms` |
| Administration | `security`, `licensing`, `deployment`, `ai` |

## 5. Главные контракты между слоями

1. **C → Rust:** typed protocol events, values, quality/status, timestamps, device identity and command acknowledgements. Worker не пишет в station database/WAL и не владеет деревом.
2. **Rust → C:** supervisor-controlled lifecycle, leases, generation/epoch fencing, bounded commands and explicit activation/revocation.
3. **Rust Core → Workbench:** versioned typed APIs/events; UI не обращается напрямую к worker и не хранит canonical engineering state.
4. **Tree → editors:** tree node reference/identity передаётся редактору; drag/drop point использует типизированную binding contract.
5. **FBD → Point Runtime:** compiled graph and scheduler consume typed signals; writes проходят command authorization.
6. **Graphics → Point Runtime:** bindings подписываются на Point/Signal API; мнемосхема не содержит protocol logic.
7. **History/Alarms/Schedules → Security:** все операции чтения/подтверждения/изменения проверяют permissions и audit.
8. **Page authoring → publish:** инженер создаёт Page Definition в Workbench; Rust проверяет typed bindings, assets и права, затем собирает versioned Page Bundle в Station Artifact.
9. **End-user presentation:** отдельный Station Presentation Runtime обслуживает только опубликованные страницы через authenticated same-origin HTTPS; браузер не обращается к C workers напрямую.
10. **Commands:** read bindings и write commands разделены; write проходит Rust authorization, validation, interlocks, audit и explicit confirmation.
11. **Deployment:** один Station Artifact и Page Bundle model для PC и JACE-like target; engineering Workbench не является обязательной частью controller runtime.

## 6. Статус и дальнейшее уточнение

- **48 уникальных Niagara XML module headings** — документированные reference profiles, не 48 доказанных реализаций AVIC.
- **50 Workbench cards** — навигационный каталог целевых функций, не readiness.
- Модули без отдельного XML-профиля (Points, FBD, Graphics, History, Schedules, Security, Licensing, Deployment, AI) показаны как AVIC функциональные подсистемы из целевой архитектуры и требований.
- Для каждого узла матрица Niagara 5 ↔ AVIC должна содержать: owner branch, API/data contract, dependency, code evidence, test evidence, readiness %.
- Readiness не повышать за документацию, схему или карточку; только за проверенный код и тесты.
- Архитектурный запрет: Python отсутствует в продукте, UI, runtime, tests, scripts, dependencies и CI.


## 7. Главный пользовательский результат — опубликованные SCADA-страницы

AVIC имеет два самостоятельных web-контекста:

1. **Engineering Workbench** — только для инженера: дерево, редакторы, SVG/HVAC library, FBD, bindings, проверка и публикация.
2. **End-user Presentation** — для оператора/пользователя: вход в систему, навигация по объекту, опубликованные мнемосхемы, реальные значения, разрешённые команды, аварии, тренды и расписания.

Целевой поток:

Engineering Workbench → Page Definition → Rust Validation/Compiler → Versioned Page Bundle → Deployment → Station Presentation Runtime → Browser

### Разделение ответственности

- **HTML5/JavaScript:** page editor и renderer; никакой прямой связи с BACnet/Modbus.
- **Rust Core:** canonical Page Model, typed binding resolver, validation, access control, publishing, artifact generation и runtime page delivery.
- **Station Runtime:** Point/Signal subscriptions, FBD, alarms, history, schedules и командный pipeline.
- **C workers:** только protocol I/O под управлением Rust Supervisor.
- **End-user session:** отдельная сессия и RBAC; пользователь не получает инженерный доступ по факту просмотра страницы.

### Требуемые свойства

- Опубликованная страница открывается в обычном браузере на ПК/планшете/телефоне без инженерного Workbench.
- Одинаковый Page Bundle и API contract на PC и JACE-class controller.
- Page Definition версионируется; публикация создаёт неизменяемый bundle с revision/hash.
- Read binding и write command — разные capability; команды авторизуются и журналируются в Rust.
- SVG assets проходят проверку/пакетирование; страницы не загружают произвольный исполняемый код.
- Offline/connection-lost и stale/uncertain quality отображаются явно.
- Доступ к страницам, точкам, командам, авариям и истории ограничен RBAC.

**Граница доказательств:** в work/niagara-workbench-html5 добавлена демонстрационная UI-область редактора/просмотра страниц. Это не подтверждает production Page Model, live bindings, Publish API, end-user authentication или PC/JACE delivery. Эти функции остаются отдельными задачами реализации и не получают readiness за демонстрационный экран.
### D. Реальный station/PX reference из загруженного архива

Обезличенный разбор station backup и PX страниц сохранён в [`NIAGARA_STATION_AND_PX_REFERENCE_RU.md`](./NIAGARA_STATION_AND_PX_REFERENCE_RU.md). Он подтверждает фактический паттерн Niagara: `Station → Services / Drivers / Apps / Graphics / Schedule`; под `Drivers` — `NiagaraNetwork`, `ModbusTcpNetwork`, `BacnetOwsNetwork`, `KnxNetwork`, далее device и points. В sample station обнаружены 37 Modbus TCP devices, 11 BACnet devices и 1 KNX device. Это reference topology, не hardcoded AVIC tree.

77 активных PX pages содержат реальные примеры `CanvasPane`, `PxInclude`, `BoundLabel`, `ValueBinding`, `SetPointBinding`, `ActionBinding`, `PopupBinding`, `AlarmConsole`, `AnalogMeter`, `ImageButton` и SVG `Picture`. Эти конструкции становятся требованиями к HTML5 Page Model / Widget Registry / Binding Resolver / Page Runtime; они не означают, что AVIC должен исполнять Niagara PX или Java.

Станционный BOG также подтверждает отдельные сервисные ветви Alarm, History, Audit/Log History, Search, Tags, Templates, Web, Fox, Users/Roles и Authentication. Workbench profile state сохраняет sidebar, console, path bar, split position и workspace profile. Engineering Workbench navigation и operator-facing published-page navigation должны оставаться разными интерфейсными режимами.
**Текущий AVIC gap (проверено по `tree_api.rs` / `station_tree_api.rs` в Workbench branch):** backend projection сейчас выдаёт FBD, Station, Networks, Network, DriverInstance, Device, Points, Discovery Inbox; `Services`, `Graphics`, `History`, `Alarms`, `Schedules` и `Users/Roles` ещё не представлены как typed tree nodes. Добавленные HTML icon mappings не означают, что API уже возвращает эти узлы. Нельзя создавать фиктивные пустые ветви: сначала Rust domain model + persistence + typed API + RBAC + tests, затем Navigator projection и contextual Workbench views.

### E. Current Rust page/service integration boundary

`avic-engineering-core/src/web_application.rs` already defines a typed `WebApplicationDocument` (Site/Folder/Page), `PageDocument`, typed page elements and reference validation; it can build immutable publication payloads. However the module explicitly does not own transactional persistence, HTTP routing, authentication/RBAC or Published Runtime. `station_tree_api.rs` currently projects `StationDomainDocument` only and does not join `WebApplicationDocument`, so Graphics → Pages is not yet in Navigator. `station_model.rs` currently owns Networks/Drivers/Devices/Points, not station Services, History, Alarms or Schedules. Next implementation should connect the existing Page Model through a persisted, RBAC-checked Rust store/API into Station Tree, then add typed persisted service domains; do not replace the current demo preview with claims of live pages before this chain exists.
