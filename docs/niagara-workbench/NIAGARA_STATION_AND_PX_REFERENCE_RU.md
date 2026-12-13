# Niagara Station / Workbench / PX reference extracted from the uploaded station archive

Дата анализа: 2026-12-13. Источник: Library archive `tridium.zip` (загружен 2026-11-19). Архив не копируется в публичный репозиторий: внутри находятся реальные сетевые адреса, учётные данные и эксплуатационные данные станции. В этом документе сохранены только обезличенные структурные сведения и агрегированные счётчики.

## 1. Формат станции и дерево компонентов

`stations/<station>/config.bog` — не plain XML. Это ZIP-контейнер с `file.xml` (Niagara bajaObjectGraph v4.0; в разобранном примере около 2.19 MB). Узлы представлены вложенными компонентами с полями имени, type, handle и module alias. Дерево строится из вложенных компонентов, а не из плоского списка тегов.

Проверенная верхушка station tree:

```text
Station
├── Services (22 service components)
│   ├── AlarmService
│   ├── BackupService
│   ├── CategoryService
│   ├── JobService
│   ├── RoleService
│   ├── UserService
│   ├── AuthenticationService
│   ├── LoggingService
│   ├── BoxService
│   ├── FoxService
│   ├── HierarchyService
│   ├── HistoryService
│   ├── AuditHistoryService
│   ├── LogHistoryService
│   ├── ProgramService
│   ├── SearchService
│   ├── TagDictionaryService
│   ├── TemplateService
│   ├── WebService
│   ├── SignalService
│   ├── PointListViewService
│   └── CareImportWizardService
├── Drivers (4 networks)
│   ├── NiagaraNetwork
│   ├── ModbusTcpNetwork
│   │   └── 37 ModbusTcpDevice components
│   ├── BacnetOwsNetwork
│   │   ├── BACnet worker / stack / COV / write-worker services
│   │   └── 11 BACnet devices (6 standard + 5 vendor-specific)
│   └── KnxNetwork
│       └── 1 KNX device
├── Apps
├── Graphics (11 top-level folders)
├── Schedule
└── other station folders / test components
```

Это reference station tree, а не обязательная фиксированная конфигурация AVIC. В AVIC дерево должно быть динамическим: Project → Station → Services / Drivers / Apps / Graphics / Schedule; под Drivers — Network → Protocol Driver → Controller/Device → Points. Не смешивать driver-owned network/device/point hierarchy с сервисами станции.

## 2. Подтверждённые object graph counts

| Компонент/тип | Количество |
|---|---:|
| Все typed object-graph nodes (включая вложенные свойства) | 19,946 |
| Modbus TCP devices | 37 |
| BACnet devices | 11 |
| KNX devices | 1 |
| NumericPoint | 239 |
| BooleanPoint | 819 |
| NumericWritable | 121 |
| BooleanWritable | 162 |
| **Четыре основных point classes вместе** | **1,341** |
| HistoryConfig | 120 |
| HistoryId | 37 |
| NumericIntervalHistoryExt | 118 |
| AlarmSourceExt | 430 |
| PxView components in station graph | 69 |
| Folder components | 88 |

Schedule-related types include WeekdaySchedule (45), DailySchedule (35), DaySchedule (35), plus date/month/year/day-of-month/composite schedule components. The station has a dedicated Schedule folder and an AHU schedule subtree.

## 3. Navigation and Workbench state

- `etc/navTree.xml` stores three host/session entries in the source archive: a local host and remote hosts. Values such as IP addresses, ports and station identity are intentionally not repeated here.
- Session agents include `workbench:FoxSessionAgent`, `platform:DaemonSessionAgent` and `platCrypto:DaemonSecureSessionAgent`.
- Saved Workbench profiles include Alarm Portal, Galileo and Help profiles.
- Profile state stores window bounds, maximized state, horizontal split position, sidebar visibility, console visibility, sidebar state and whether the path bar uses the navigation file.
- Both desktop and mobile navigation files exist. Each points to a Home presentation page through a station ORD.

**UI consequence:** AVIC Workbench shell needs persistent left navigation/sidebar, adjustable split, console/diagnostics visibility, path/ORD navigation and saved workspace/profile state. These are separate from the station's operational published-page navigation.

## 4. PX page archive and presentation model

The archive contains 82 `.px` files in total: **77 active presentation files and 5 files in a trash folder**. There are 69 PxView components in the station object graph. These counts are different: a file may exist without being currently mounted as a station PxView.

Across the 77 active PX files, extraction found:
- 10,409 XML presentation elements;
- 1,370 BoundLabelBinding;
- 324 ValueBinding;
- 51 PopupBinding;
- 75 PxInclude;
- 243 ImageButton;
- 1,345 Picture;
- 1,444 BoundLabel;
- 1,378 Label;
- 8 AnalogMeter;
- 2 AlarmConsole;
- 65 SetPointBinding and 135 ActionBinding.

The pages use Niagara PX 1.0 with `workbench:WbPxMedia`, imports, ScrollPane/CanvasPane, absolute layout geometry, PxInclude, widget elements and nested binding elements. The 77 files import these modules at these frequencies: `bajaui` 77, `gx` 77, `baja` 75, `kitPx` 74, `converters` 54, `workbench` 34, `alarm` 2.

### Confirmed presentation patterns

- Canvas-based pages use a fixed design viewport (examples: 1920×1080 and 3840×2160) with fit-ratio scaling.
- Header and common navigation graphics are reused via PxInclude.
- ImageButton provides navigation and popup launch.
- BoundLabel and ValueBinding connect live station points to displayed values.
- SetPointBinding and ActionBinding expose operator interactions.
- AlarmConsole binds to the station AlarmService.
- AnalogMeter visualizes numeric point values.
- Picture can reference SVG assets from the graphics library; the source includes HVAC/piping SVGs from `kitPxN4svg`.
- PopupBinding and hyperlink bindings open related pages and overlays.
- Home and mobile Home pages are separate navigation targets.

## 5. What this means for AVIC HTML5

Implement these as explicit HTML5 page/runtime concepts, not as a Swing clone:

1. **Station tree model:** typed components, stable IDs/handles, parent-child relations, module/profile metadata, services and driver network containers.
2. **Published page model:** reusable page definitions, viewport/layout, widgets, assets, includes, popup/page navigation and responsive variants.
3. **Bindings:** read-only value binding, formatted text binding, status/quality binding, write/setpoint binding and action binding. Every write must pass Rust authorization and Command Ownership.
4. **Graphics renderer:** SVG/image assets, labels, shapes, meters, buttons, grids and reusable includes; no dependency on Python or Java runtime.
5. **Operational panels:** alarms, trends/history and schedules must bind to Rust services and remain authorization-aware.
6. **Workbench shell state:** sidebar/tree, workspace tabs, inspector, console/diagnostics, split position and persisted workspace profile.
7. **Separate published UI:** station page navigation for operators is not the same thing as engineering Workbench navigation.

## 6. Source boundaries and safety

The source archive is used only as a private analysis reference. Raw BOG/PX, network endpoints, credentials, user names, real point identifiers and station operational values are not copied into the AVIC public repository. The counts and generic component names above are sufficient to define the product model without exposing station configuration.

This archive is historical and site-specific. Its component counts, page names and network mix are not a universal Niagara schema and do not grant AVIC implementation readiness. Readiness remains governed by verified AVIC code, integration and acceptance tests.
## 7. Проверенный разрыв текущей AVIC Station Tree projection

В проверенной рабочей ветке `work/niagara-workbench-html5` (backend source `avic-engineering-core/src/tree_api.rs` + `station_tree_api.rs`) текущий `TreeNodeKind` включает Project/Applications/Application, FBD folders/pages/blocks/connections, Station, Networks/Network/DriverInstance/Device, Points/Virtual/Derived Points и Discovery Inbox/Observation. `station_tree_api.rs` реально строит под Station `Networks` и `Points`, добавляет Discovery Inbox при наличии observations и переносит FBD под единственную Station. **Он пока не строит Niagara-style `Services`, `Graphics`, `Schedule`, `History`, `Alarms`, `Users/Roles` branches.**

UI icon map дополнен распознаванием service/presentation node kinds, но это только отображение и не создаёт такие узлы в API. Не выдавать icons или меню за интеграцию. Следующая backend работа должна добавить типизированные Rust-owned domain models, persisted resources, API projection, permissions and tests для Station Services, Page/Graphics resources, Schedules, History и Alarms; после этого их можно показывать в Navigator. Не создавать пустые фиктивные папки, если соответствующая модель/API ещё отсутствует.

Целевая форма дерева после появления моделей:

```text
Project
└── Application
    └── Station
        ├── Services
        ├── Drivers
        │   └── Network → Driver → Device → Points
        ├── FBD
        ├── Graphics → Pages
        ├── History
        ├── Alarms / Events
        └── Schedules
```

### 7.1. Existing AVIC Page Model contract and integration gap

Rust already contains `avic-engineering-core/src/web_application.rs`: `WebApplicationDocument` with Site/Folder/Page nodes, `PageDocument` viewport and elements, typed `PageElementKind` (Heading/Text/Card/Image/PointValue/Graphic/Divider/Link), stable point/graphic/asset references, validation and immutable publication payload construction. This is useful foundation, but the module header explicitly leaves transactional persistence, server-side RBAC, HTTP routing and Published Runtime to the Host. `station_tree_api.rs` does not yet accept/project `WebApplicationDocument`, so Graphics → Pages is not yet present in the canonical Navigator. Do not confuse an existing typed contract with a complete persisted/published end-user system.

`station_model.rs` currently models Station → Networks → Drivers → Devices and station-owned Points; it does not yet persist Station Services, schedules, history or alarm configuration. Those need typed Rust-owned models and stores before their tree branches are emitted.
