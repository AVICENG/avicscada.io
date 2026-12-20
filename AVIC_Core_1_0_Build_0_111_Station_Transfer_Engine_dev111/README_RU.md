# AVIC SCADA / AVIC Core 1.0

**Единая продуктовая линия разработки:** Rust Engineering Core + Rust Station Runtime + Rust Supervisor + HTML5 Engineering Workbench + изолированные protocol Workers.

**Срез аудита:** 2026-12-20  
**Проверяемая ветка:** `fix/niagara-web-pages-station-tree-validation-v2`  
**PR интеграции Workbench / Station:** [#270](https://github.com/AVICENG/avicscada.io/pull/270)  
**Exact HEAD и результаты CI:** ведутся в [`docs/MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md`](../../docs/MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md);  
**Статус:** DEVELOPMENT / NOT PRODUCTION ACCEPTED.

Этот файл — описание всего продукта и фактических границ готовности. Старые DEV-документы ниже по дереву — история отдельных работ, а не отдельные продукты и не основание объявлять AVIC готовой.

## 1. Что такое AVIC

AVIC — инженерная и эксплуатационная SCADA/Station-платформа, функционально ориентированная на Niagara Workbench и Niagara Station. Niagara XML/JAR/ZIP служат источником поведения, типов, связей, менеджеров и операторских сценариев. Реализация AVIC — собственная, нативная, без построчного переноса Niagara Java.

Продукт должен обеспечивать единый путь:

`HTML5 Workbench → Rust Engineering API/Core → Station Artifact → Rust Supervisor → Protocol Worker → Device → Station Runtime → HTML5`

Вся конфигурация принадлежит канонической Rust Engineering Model. Текущие runtime значения принадлежат Station Runtime и не записываются обратно в инженерную конфигурацию как побочный эффект отображения.

## 2. Нормативная архитектура

| Слой | Единственная ответственность |
|---|---|
| HTML5 Workbench | Проекты, Station Navigator, managers, property sheets, редакторы, страницы оператора и диагностика. UI не выполняет протокольный I/O и не владеет автоматизацией. |
| Rust Engineering Core | Каноническая модель Project/Station/Network/Driver/Device/Point, типы, связи, транзакции, валидация, discovery inbox и подготовка артефактов. |
| Rust Engineering API / Host | Аутентифицированные, scoped HTTP API; проверка principal/RBAC; композиция пользовательской сессии и Engineering services. |
| Rust Station Runtime | Point/Signal Runtime, quality, FBD execution/scheduler, alarm/event/history state, command lifecycle и admission телеметрии. |
| Rust Supervisor / Runtime Host | Единственный владелец процессов Worker, leases, process identity, lifecycle, generation/epoch fencing, recovery и deployment coordination. |
| Protocol Workers | Изолированный протокольный I/O. Worker не владеет инженерной моделью, Historian или Alarm Store. |

### Правила, которые нельзя обходить

1. **BACnet остаётся C Worker.** Не удалять C из BACnet и не переносить BACnet protocol I/O в Python.
2. **Остальные драйверы — Rust Workers**, если для отдельного протокола не утверждено иное; Modbus TCP/RTU не создавать заново на C.
3. Rust владеет всеми менеджерами, конфигурацией, командами, качеством, историей и бизнес-логикой.
4. C Worker не пишет в базу/историю и не публикует напрямую в UI. Телеметрия идёт по authenticated Worker Data Plane прямо в Station Runtime.
5. Любая запись в устройство — только через Rust Command Engine: `LEASE → ARB → VALID`; протокольный ACK не равен readback.
6. Generation, epoch, session и sequence fencing обязательны. Старый Worker или старый sample не может менять актуальное состояние Station.
7. Нет фиктивных экранов и действий, выдаваемых за подключённые функции. Если API или Runtime отсутствует, UI прямо сообщает об этом.
8. Python запрещён в продукте, UI, runtime, тестах, сборке и release payload. Не добавлять Python harness/guard/fallback.

## 3. Пользовательский сценарий единого продукта

Это целевой сквозной сценарий приёмки. Он должен работать как единая система, а не как набор демонстраций:

1. Инженер входит в Workbench и открывает Project.
2. Создаёт или открывает Station.
3. Добавляет Network и Driver через соответствующий Niagara-подобный Manager.
4. Запускает Discover/Learn. Ответы Worker попадают в Discovery Inbox как неподтверждённые наблюдения.
5. Инженер проверяет идентичность устройства и явно принимает его в каноническую Station Model.
6. Device Manager и Point Manager показывают устройства и точки в дереве; Property Sheet отображает фактически сохранённые свойства и bindings.
7. Rust Supervisor запускает доверенный Worker; Station Runtime подтверждает его session и принимает телеметрию с правильными Point ID, Source ID, Generation, Sequence, Timestamp и Quality.
8. FBD compiler валидирует граф, Artifact pipeline активирует версию, Scheduler исполняет логику, результаты попадают в canonical Points.
9. Оператор видит alarms/events, trends/history и актуальные значения.
10. Оператор управляет только разрешёнными writable points. Command Engine выполняет команду, затем отдельное чтение подтверждает физический readback.
11. Инженер создаёт страницу, привязывает её к canonical Points, публикует неизменяемую ревизию; пользователь открывает опубликованную страницу с собственными правами.
12. Deployment, restart, rollback и audit сохраняют целостность Generation и истории действий.

Пока любой критический переход этого сценария отсутствует, AVIC остаётся development-сборкой.

## 4. Что уже есть в текущей продуктовой линии

### Engineering Workbench / Tree

- HTML5 shell с верхними меню, toolbar, Nav/Palette docks, центральной рабочей областью и нижними Console/Validation/Events/Jobs.
- Rust-backed Project/Station Tree с пагинацией, поиском, breadcrumbs и runtime overlay.
- Driver Property Sheet, scoped read API, контекстные действия и доступность с клавиатуры.
- Обзор модулей показывает реальные статусы интеграции и не подменяет отсутствующие редакторы макетами.
- Web Pages имеют Rust-owned immutable revision/publication store и проверки Point bindings.

**Ограничение:** HTML/JS и browser regression существуют, но production authentication/bootstrap/launcher и полная приёмка пользовательского пути ещё не подтверждены.

### Rust Core / Station / Supervisor

- Пять crates в Cargo workspace: Engineering Core, Engineering API, System Runtime, Engineering Host, Security Core.
- Канонические Station/Driver/Point модели, transactional stores, Tree API, manager contracts и discovery inbox.
- Rust Supervisor владеет Worker lifecycle и OS process identity.
- Есть Linux UDS и Windows Named Pipe направления, Worker Data Plane SDK и generation-fenced ingress foundations.
- FBD имеет Rust compiler/runtime foundation, Boolean и часть F64 execution, quality propagation и scheduler.

**Критический production gap:** standalone `avic-runtime-host` сейчас запускается через `HostControlRuntime::start_production(...)`, а не через `start_production_with_provisioning(...)`. В его startup прямо указано `driver_instance_provisioning=disabled`. Production admission authority и криптографический Host↔Station handshake authority в проверенных production composition files не подтверждены. Нельзя включать provisioning тестовыми authority или ослаблять fail-closed проверки.

### Protocol workers

| Подсистема | Фактическая граница |
|---|---|
| BACnet/IP | Отдельный C Worker, discovery/read foundations и Rust lifecycle/data-plane foundations. Полный независимый simulator → C Worker → authenticated Rust ingress → Station Point Runtime acceptance и весь BACnet feature set ещё не закрыты. |
| BACnet Server / COV | Ветка PR #278 содержит server APDU/RPC/COV реализацию, но она не считается интегрированной в эту продуктовую линию, пока не перенесена, не согласована и не проверена на exact HEAD. |
| BACnet MS/TP | Есть codec/FSM/HAL foundation и отдельный target. Operational Worker, serial lease, Supervisor wiring и полный PTY/COM/RS-485 путь ещё не приняты. |
| Modbus TCP | C Worker в этой ветке не является нормативным target для дальнейшего развития; целевая реализация — Rust Worker. Нужен подтверждённый simulator read/write/readback через Station Runtime. |
| Modbus RTU | Rust driver target и общий serial lease path должны быть доведены до operational serial lifecycle и PTY/COM/physical RS-485 acceptance. |
| KNXnet/IP | C Worker и transport/data-plane SDK foundations существуют. Admission реального telegram в настоящий Station Runtime и полный quality/reconnect/write path не приняты. |
| SNMP | В реестре и менеджерах есть контракты; исполняемый acquisition path в ранее проверенной реализации возвращает `not_ready`. Не считать SNMP рабочим драйвером. |

## 5. Остальные продуктовые подсистемы

| Подсистема | Фактический статус |
|---|---|
| FBD | Rust compiler/runtime foundation. Не production accepted: ограниченная библиотека блоков; нет полной сериализуемой модели страниц/параметров, подписанного Artifact activation, authenticated input adapter и Command Gateway outputs. |
| Graphics / Pages | Есть Station Web Page model и immutable publication revisions. Полный визуальный редактор Niagara-паритета, пользовательский auth/runtime и end-to-end публикация требуют приёмки. |
| History / Trends | Есть отдельные основы хранения и Point snapshots. Полный History Manager, retention/rollover, trends UI, export и field acceptance не подтверждены. |
| Alarms / Events / Audit | Core/Audit foundations существуют. Полный независимый Event Manager, Niagara-подобный Alarm lifecycle/UI, routing/ack/shelving и end-to-end audit acceptance не закрыты. |
| Schedules / Calendars | Есть модели/хранилища и отдельные импортные ветки. Полный Schedule Manager, execution/time-zone/exception semantics и публикация в Station Runtime не приняты. |
| Security / RBAC | Security Core и scoped API foundations существуют. Production user/session bootstrap, SecretStore integration, service-pinned trust and audit acceptance должны быть замкнуты. |
| Licensing | Архитектурные требования описаны; полноценная офлайн-лицензия, host binding, entitlement enforcement и activation/renewal acceptance не подтверждены. |
| Deployment / Recovery | Есть Supervisor lifecycle и артефактные основы; полный signed artifact stage/validate/activate/rollback, PC↔controller/JACE parity и field recovery не приняты. |

## 6. Общие команды проверки

Из каталога Rust workspace:

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Эти команды — общие quality gates. Успешный Cargo workspace не заменяет C Worker tests, HTML browser tests, protocol simulator E2E, физическую приёмку и security/deployment acceptance. Точные CI workflow и job artifacts фиксируются на каждом exact HEAD.

## 7. Правило статуса

- **SOURCE** — код присутствует.
- **UNIT TESTED** — тесты выполнены и прошли.
- **INTEGRATED** — проверен путь между соседними слоями.
- **E2E ACCEPTED** — полный пользовательский сценарий прошёл на exact HEAD.
- **PRODUCTION ACCEPTED** — E2E, отказоустойчивость, безопасность, эксплуатация и поддерживаемые ОС приняты.

Нельзя повышать статус по наличию PR, документа, тестового сценария, CMake target, simulator startup или зелёной сборки без выполнения соответствующего уровня.

## 8. Ближайшая последовательность продуктовой сборки

1. Довести общий Rust/Core CI на этой интеграционной ветке до Linux + Windows PASS и сохранить exact-head evidence.
2. Закрыть production Runtime Host composition: production admission evidence, криптографический handshake, endpoint manager и настоящий Station Runtime control client; только затем включать DriverInstance provisioning.
3. Замкнуть один полный BACnet/IP вертикальный сценарий: Workbench → Manager → Discover/Learn → Station acceptance → Worker → Runtime Point → UI.
4. Замкнуть такой же вертикальный сценарий для Rust Modbus TCP, затем Modbus RTU.
5. Интегрировать BACnet Server/COV в ту же Station модель и общий Runtime ingress; отдельный runtime или второй owner не создавать.
6. Подключить FBD Artifact activation и authenticated Point inputs; затем Alarm/Event/History/Schedule services.
7. Замкнуть Pages publication, operator RBAC, licensing, deployment, recovery и PC/controller parity.
8. Выполнить cross-platform, simulator, failure-injection, soak и hardware acceptance. Только после этого выпускать AVIC как продукт.

**Текущий запрет на выпуск:** AVIC не является production-ready SCADA. Это интегрируемая development-линия с существенными работающими foundations, но с открытыми системными блокерами в Host provisioning, protocol E2E, FBD activation, эксплуатационных менеджерах и публикации.
