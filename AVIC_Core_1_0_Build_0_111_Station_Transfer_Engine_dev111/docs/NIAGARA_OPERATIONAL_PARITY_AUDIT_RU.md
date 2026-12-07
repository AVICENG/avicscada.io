# Niagara operational services → AVIC: coverage audit (RU)

**Дата среза:** 2026-12-07  
**Проверенная база:** PR #203 head `2fb469506ae882ab93318fcb3fdfbe5bc3850ae2`; PR #204 head before this audit `81547a0dcaa5220715685ba3bbb639b17f6e1ab8`.  
**Назначение:** не допустить пропуска эксплуатационных разделов Niagara при переходе AVIC на Rust Station Runtime + HTML5 Workbench.

## Правило достоверности

Статус относится к целевой архитектуре AVIC (Rust + HTML5), а не к историческим Python-модулям в каталоге DEV111.

- **Есть в Rust** — код находится в целевой Rust-линии и имеет проверяемый контракт.
- **Основа / частично** — существует ограниченная Rust-механика, но нет полного сервиса/сквозного сценария.
- **Нет в Rust** — в проверенном дереве PR #203 соответствующий сервис/API не обнаружен.
- **Legacy Python** — функциональность встречается в старом Python Core. Это не считается готовностью и не является разрешением сохранять Python в целевой архитектуре.
- **Не принято** — UI/документ/заглушка не доказывает работающую функцию.

Наличие названия в каталоге Workbench, документации или старом UI не является реализацией.

## A. Эксплуатационные разделы

| Раздел Niagara / AVIC | Что необходимо в полноценном продукте | Фактическое состояние целевой Rust-линии | Статус |
|---|---|---|---|
| Trend Viewer | Многоканальные графики, курсоры, диапазон времени, оси/единицы, quality, zoom, compare, таблица, export | Point Runtime и quality primitives есть. Rust Historian, history API, chart UI и archive collector в проверенном дереве не обнаружены. Старый Python HistoryService хранит sample/query/rollup, но это legacy. | Нет в Rust |
| History Configuration / Extensions | Выбор точек, on-change/COV/interval, deadband, частота, буферизация, политика хранения | Нет Rust-модели history extension и конфигурационного workflow. Старый Python append принимает samples, но acquisition/collector не завершён. | Нет в Rust |
| Schedule Manager | Недельные расписания, несколько периодов в день, календарь, исключения/праздники, приоритеты, типизированные значения | Нет Rust Schedule Service/модели/API/UI. Legacy Python ScheduleService и локальные FBD интеграции не входят в целевую линию. | Нет в Rust |
| Schedule Execution | Вычисление активного значения по времени/календарю и публикация intent в Station Runtime | Не обнаружен. Необходимо выполнять в Rust Station Runtime; применение к физическому объекту только через Command Engine. | Нет в Rust |
| Manual Override | Временный override с причиной, сроком действия, приоритетом, правами и audit | Нет целевого Rust-контракта. Нельзя реализовывать как прямую запись в Point или обход Command Engine. | Нет в Rust |
| Alarm Engine | Состояния тревоги, жизненный цикл, приоритет, source, дедупликация, возврат в норму, latch/deadband/delay | Есть Critical Event Journal codec/store как ограниченная основа приёма критических событий. В комментариях к store прямо исключены deduplication и Alarm Engine publication. Полного Alarm Engine не обнаружено. | Основа / частично |
| Alarm Console | Активные/неподтверждённые/возвращённые тревоги, фильтры, сортировка, acknowledge/comment, shelving/suppression policy | Rust Alarm API и HTML Alarm Console в проверенной линии не обнаружены. | Нет в Rust |
| Alarm History | Отдельная история переходов тревоги: raised, acknowledged, returned, shelved, unshelved; actor и timestamps | Rust Alarm lifecycle/history не обнаружены. Critical Event Journal не является Alarm History. | Нет в Rust |
| Alarm Routing / Portal | Классы, маршруты, получатели, escalation, межстанционная видимость и права | Не обнаружено. Требует отдельного routing service, delivery state, retry и authorization. | Нет в Rust |
| Event Journal | Системные/операционные события Runtime, Worker, Driver, Network, Deployment, Schedule; фильтр, корреляция, экспорт, retention | Critical Event Journal имеет версионированный codec и bounded single-writer store; это ещё не полный Event Service. Store не выполняет dedup, rotation, публикацию в Alarm Engine или protocol ACK. | Основа / частично |
| Audit History | Кто/что/когда изменил, old/new, причина, session, authorization result; tamper evidence | В целевой Rust-линии PR #203 не обнаружен полноценный Engineering Audit Service. Python hash-chain AuditService — legacy и не доказывает Rust readiness. | Нет в Rust |
| System / Log History | Диагностические сообщения приложения, уровни, subsystem, stack/error context, correlation, bounded retention | Отдельный Rust log service/API/UI в проверенном дереве не обнаружен. Не смешивать с Event Journal и Audit. | Нет в Rust |
| Notifications | Email/webhook/push, durable outbox, delivery attempts, retry, routing, suppression | Нет целевого Rust notification service/adapters. Legacy Python outbox не считается готовностью. | Нет в Rust |
| Reports | Отчёты по тревогам, трендам, событиям, расписаниям и оборудованию; шаблоны, расписание генерации, export | Rust Report Service и законченный HTML workflow не обнаружены. | Нет в Rust |

## B. Инженерные и платформенные разделы, которые нельзя забыть

| Раздел | Обязательный функционал | Целевой статус по проверенной линии |
|---|---|---|
| Point Manager / Point List | Канонические Station Point IDs, поиск, фильтры, теги, массовый просмотр, ссылки на FBD/Graphics/History/Alarms, dependency preview | Station-owned Point model и tree/API foundation есть; полноценные Point Manager views, cross-reference service и history/alarm tabs отсутствуют |
| Device Manager | Список устройств, verified identity/evidence, properties, point import, commissioning и диагностика | Rust Station model хранит Network/Driver/Device и verified identity. Полный Device Manager workflow и commissioning UI не доказаны |
| Network / Driver Manager | Networks, driver instances, transports, capabilities, discovery/import jobs, lifecycle, health | Каноническая Rust Station модель и Driver Interface read endpoint есть; discovery jobs, полноценный runtime mapping и lifecycle view ещё не завершены |
| Graphics / Px | Pages, symbols, palettes, typed bindings, relative bindings, animation, runtime rendering, actions | В PR #204 зафиксирован cross-reference контракт; полноценная Rust Graphics model/API/editor отсутствует |
| FBD / Wiresheet | Pages, blocks, typed links, validation/compiler, online values, point input/output bindings | Rust FBD graph/type validation и runtime foundation есть. Persisted Station-owned FBD input bindings и cross-reference API ещё отсутствуют; FBD ownership пока Application-scoped |
| Tags / Tag Dictionary | Единый словарь, tag definitions, hierarchies, queries и reusable semantic classification | Целевой Rust tag service не обнаружен |
| Search / Locator / Cross References | Поиск всех типов объектов, ORD-like navigation, references Point ↔ FBD ↔ Graphics ↔ Alarm ↔ History | HTML5 tree/search foundation есть; полноценный Rust Cross-Reference Service и reference index отсутствуют |
| Palette / Module Catalog | Typed components, versions, compatibility, signed packages, install/upgrade/remove | Полноценный Rust module/package lifecycle не доказан |
| Station / Platform Manager | Station start/stop/restart, services, health, process status, controlled maintenance | Supervisor и Station Runtime foundations есть; полная связка activation/deactivation с Workbench и service manager ещё не доказана |
| Jobs / Tasks | Длительные операции, progress, cancellation, retries, result/error, audit | Отдельный целевой Rust Jobs service/API/UI не обнаружен |
| Backup / Restore / DR | Consistent station backup, artifacts/config/history policy, integrity verification, restore preview, rollback, DR drill | В целевой Rust линии полного Backup/Restore workflow не обнаружено |
| Provisioning / Deployment | Artifact build/sign, stage/activate, generation fencing, fleet rollout, rollback | Deployment/Artifact foundations присутствуют; полный операторский UI и fleet workflow не доказаны |
| Users / Roles / Security | Server-side RBAC/scopes, sessions, credential lifecycle, secured objects, audit | В PR #203 UI использует authenticated same-origin fetch; полный end-to-end authz matrix для всех operational APIs не доказан |
| Certificates / Trust | TLS identity, trust store, issue/import/rotate/revoke, expiry checks | Не обнаружено |
| Licensing | Host identity, signed offline license, features/point limits, activation/revocation | Отдельные архитектурные требования AVIC существуют; целевой Rust licensing workflow в проверенной линии не доказан |
| Time Management | Station timezone, DST, NTP state, clock quality; explicit permission for BACnet device time sync | Не обнаружен полный Rust Time Service; BACnet time sync остаётся отдельной защищённой командой |
| Diagnostics / Health Center | CPU/memory/disk, process/worker health, protocol errors, queue depth, watchdog, IPC and data-plane health | Supervisor lifecycle/worker primitives есть; агрегированный Station Health Center и HTML diagnostics workflow отсутствуют |
| Inter-station / Alarm Portal | Published data, remote history/alarm visibility, peer auth, ownership, failover | Не обнаружено законченного межстанционного сервиса |
| Mobile / Remote Access | Responsive views, notification delivery, secure remote access and session policy | HTML5 layout foundation exists; full mobile/remote operational acceptance not established |
| Electronic Signature / Approvals | Reason, re-authentication, dual approval, immutable record, secure alarm/history operations | Не обнаружено. Не заявлять нормативное соответствие без отдельной validation program |
| Service / Maintenance | Asset maintenance history, work orders, service intervals, diagnostics and replacement history | Не обнаружено |
| Energy / Analytics | Metering, aggregation, missing-data policies, KPIs, energy reports and alarm rules | В Rust-линии не обнаружено; не путать с AI point context |

## C. Архитектурные границы, обязательные для реализации

1. **Rust Station Runtime — владелец runtime-истины.** Он хранит Point/Signal state, quality, FBD execution, schedule evaluation и alarm state. HTML5 только отображает/запрашивает действия.
2. **C Workers — источники protocol I/O, не владельцы истории и тревог.** Worker event/telemetry сначала проходит проверку Station ingress: Worker ID, Driver Instance, Station, Artifact ID/Generation, Epoch, Session, sequence, schema и ownership.
3. **Supervisor не становится горячим брокером телеметрии.** Data Plane идёт от C Worker к Station Runtime по выделенному transport. Control Plane отвечает за lifecycle и fencing.
4. **Тренды не равны Event Journal.** Historian хранит samples по Point ID с quality/time/source; Event Journal хранит дискретные события; Alarm History хранит state transitions; Audit хранит действия/изменения субъектов.
5. **ACK тревоги не является ACK команды.** Acknowledge — действие оператора над Alarm state. Command ACK/NACK — результат принятия команды. Физический readback — отдельное наблюдение.
6. **Schedule создаёт intent, а не прямую запись.** Любое воздействие на физический объект проходит Command Gateway/Engine: Lease → Arbitration → Validation, interlock, generation fencing, audit и readback.
7. **Generation consistency.** Тренды, тревоги, расписания, FBD, Graphics и Points должны быть привязаны к Station и активной Artifact Generation. После замены поколения старые сессии/команды fencing.
8. **История переживает перезапуск.** Durable storage, recovery, bounded writes, rotation/retention, backup/restore и экспорт — обязательные свойства, не опциональная косметика.
9. **No fabricated UI.** Раздел нельзя помечать готовым, пока не подключены реальный Rust API, авторизация, persistent storage, UI и сквозные тесты.

## D. Критерии готовности каждого эксплуатационного раздела

Раздел получает статус **готов** только после выполнения всех пунктов:

- Rust domain model + durable storage + schema/version migration;
- Station ownership, Point ID references, Artifact Generation and quality/time semantics;
- authenticated API с серверными scopes и audit;
- HTML5 рабочее представление с поиском, фильтрами, состояниями загрузки/ошибки/пустого результата;
- unit, persistence/recovery, negative/security, concurrency and integration tests;
- browser E2E на Windows и Linux, включая отказ/восстановление;
- русская инструкция инженера и администратора;
- доказанная интеграция с C Worker/Station Runtime там, где требуется;
- явно перечисленные ограничения и неподтверждённые аппаратные сценарии.

## E. Рекомендуемый порядок реализации

1. **Общий Event/Audit foundation** — раздельные typed contracts, persistent store, correlation, generation fencing, API scopes.
2. **Alarm Engine + Alarm Console + Alarm History** — источник состояния, transition journal, acknowledge, routing, notification outbox.
3. **Historian + Trend Viewer** — конфигурация history extensions, collector из Point Runtime, bounded persistence, query/rollup, график и export.
4. **Schedule Service + Schedule Manager** — timezone/calendar/DST, weekly + exception schedule, runtime evaluation, override policy, Command Engine intent.
5. **Diagnostics / Health Center + Jobs** — Worker/Station health, queue/IPC/quality, длительные задачи и системные журналы.
6. **Point Manager + Cross References** — единый навигатор Point ↔ FBD ↔ Graphics ↔ Alarm ↔ History.
7. **Reports + Notifications** — отчётные представления, export, delivery routing/retry.
8. **Platform / Backup / Provisioning / Security UI** — управление станциями, восстановление, сертификаты, роли, fleet rollout.
9. **Service/Maintenance, Energy/Analytics, Mobile/Remote, E-Signature** — отдельные модули после эксплуатационного ядра.

## F. Результат проверки на 2026-12-07

- В PR #203 есть Rust Engineering Core, Rust Station Runtime, FBD runtime foundations, Point quality/freshness, Worker supervision и read-only HTML5 Workbench.
- В Rust System Runtime присутствуют `critical_event_journal` и `critical_event_store`, но их код явно ограничен codec/store этапом и прямо не реализует Alarm Engine publication.
- В проверенном Rust дереве PR #203 не обнаружены отдельные полноценные модули/API для Historian, Trend Viewer, Schedule Service, Alarm Engine, Alarm Console, Alarm History, Event Service, Audit Service, Reports, Notifications или Health Center.
- Исторические Python сервисы HistoryService, ScheduleService, AlarmService, EventService и AuditService встречаются в legacy DEV111. Они не засчитываются как готовность целевой архитектуры и должны быть перепроектированы/перенесены в Rust, а не оставлены в Python.
- PR #203 Workbench пока не подключает operational views (Trends/Schedules/Alarms/Events/Reports). Не заявлять их как готовые по наличию статических пунктов меню или старых UI.
- Это source audit по проверенному commit, а не тестовый отчёт. В рамках этого аудита сборка и тесты не запускались.
