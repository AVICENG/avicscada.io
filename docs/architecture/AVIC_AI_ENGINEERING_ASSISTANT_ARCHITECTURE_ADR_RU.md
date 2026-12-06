# AVIC AI Engineering Assistant — архитектура и точки интеграции

**Статус:** SPECIFIED. ADR фиксирует целевую архитектуру и контракты входа ИИ. Он не означает, что модель, UI, сетевые адаптеры или применение изменений уже реализованы.

## 1. Решение

AVIC предоставляет единый сменный AI Engineering Assistant через Rust AI Gateway. ИИ — вспомогательный инженерный контур, а не часть детерминированного Runtime и не владелец инженерной модели.

Целевой стек остаётся Rust + C + HTML5/JavaScript. Python не является частью AI/runtime архитектуры и не получает новых обязанностей.

Внешняя или локальная модель заменяется без изменения доменных API AVIC. Модель не получает прямой доступ к файловой системе проекта, базе данных, C Workers, Supervisor, Station Runtime, физическим точкам или командным каналам.

## 2. Пользовательские точки входа

Один помощник доступен из контекста Workbench, а не только из отдельной страницы чата:

1. **Сеть и IP-инфраструктура:** анализ интерфейсов, подсетей, маршрутов, адресации, доступности и топологии; объяснение результатов discovery; выявление конфликтов и ошибок конфигурации; подготовка безопасного плана изменений.
2. **Устройства и протоколы:** помощь с BACnet, Modbus, SNMP и другими драйверами; разбор обнаруженных устройств и точек; предложения по классификации и импорту. Идентичность производителя/модели опирается на подтверждённые данные, а не на догадки модели.
3. **FBD Engineering:** построение и объяснение схем по текстовому описанию; подбор типизированных блоков; предложения соединений; поиск незадействованных сигналов и ошибок; помощь с повторно используемыми шаблонами.
4. **Мнемосхемы и bindings:** предложение привязок канонических Point/Signal IDs к элементам графики; проверка совместимости и отображение неопределённости. ИИ не создаёт физические точки и не подменяет их идентичность.
5. **Диагностика и эксплуатация:** объяснение тревог, событий, Quality/Freshness, трендов и журналов; поиск вероятных причин с доказательствами; рекомендации по проверкам. Никакого автоматического управления оборудованием.
6. **Документы и проектирование:** извлечение сведений из спецификаций, схем и паспортов; подготовка ведомостей, перечней сигналов и черновой структуры проекта с точными ссылками на исходные фрагменты.
7. **Обучение и навигация:** контекстные объяснения интерфейса, FBD и инженерных операций; помощь в поиске функций и документации.

## 3. Архитектура

Workbench (HTML5/JavaScript) → authenticated Rust Engineering API → **Rust AI Gateway** → Context Provider + Tool Registry + Policy/RBAC → сменный Model Adapter (локальный или внешний) → типизированный AI Change Set → Preview/Diff → доменная Rust Validation → явное Approval инженера → штатный доменный сервис / Deployment workflow → Audit.

AI Gateway — единственная точка интеграции моделей. Все инструменты вызываются только через серверный allow-list. Модель получает минимально необходимый контекст с учётом прав пользователя и выбранного System Project / Application / Station / Target.

### 3.1 Обязательные контракты

- **AiGateway:** принимает запросы от аутентифицированного пользователя и управляет сессией/корреляцией.
- **AiContextProvider:** выдаёт минимальный read-only контекст с project/application/target revisions, происхождением и временными границами данных.
- **AiToolRegistry:** описывает типизированные операции, scopes, режим read-only/proposal и ограничения. Никаких произвольных shell, SQL, filesystem или raw IPC инструментов.
- **AiModelAdapter:** сменный адаптер провайдера; секреты провайдера хранятся только в защищённом SecretStore, не в проекте и не в prompt.
- **AiChangeSet:** версионированное предложение изменений с точным scope, expected revisions, источниками/обоснованием и списком операций.
- **AiPreviewService:** показывает инженеру конкретный diff, затрагиваемые объекты, риски и зависимости.
- **AiValidationService:** вызывает авторитетные валидаторы Rust-домена; ответ модели не считается проверкой.
- **AiApprovalService:** фиксирует подтверждение конкретного Change Set конкретным пользователем и ревизиями.
- **AiAuditService:** журналирует запрос, модель/версию адаптера, использованные инструменты, evidence references, результат проверки, решение пользователя и результат применения.

## 4. Безопасность и границы полномочий

1. ИИ не имеет прямого доступа к C Workers, Rust Supervisor, Station Runtime или Command Engine.
2. ИИ не может выдавать команды физическим выходам, создавать override, менять priority или обходить LEASE → ARB → VALID.
3. Командные действия не входят в разрешённый AI Tool Registry. Даже предложение command request должно проходить отдельный инженерный workflow и штатный Command Engine.
4. Discovery по умолчанию read-only и ограничен выбранными интерфейсами/сегментами, разрешённым профилем и rate limits. Никакого произвольного сканирования сети.
5. Изменение IP, маршрута, VLAN, параметров интерфейса или сетевого устройства — только через preview, проверку риска потери связи, подтверждение инженера и процедуру восстановления. Секреты и пароли не доступны модели.
6. FBD предложения проверяются Rust Compiler: точные block type/version, порты, типы, единицы, связи, циклы, state schema, target capabilities, bindings, ownership и command authority.
7. Неоднозначные bindings, неизвестная модель устройства и неподтверждённые факты явно маркируются. Модель не имеет права придумывать manufacturer/model, адреса или значения.
8. AI Change Set привязан к exact Project/Application/Target identity и expected revisions. Любое изменение после формирования предложения делает его stale и требует нового preview/validation.
9. Approval привязан к хэшу конкретного Change Set и ревизиям. Изменение содержимого аннулирует approval.
10. Все операции ограничены RBAC scopes, размером, временем, rate limits и audit policy. Ошибка/таймаут модели не влияет на Runtime.
11. Данные проекта не отправляются внешнему провайдеру без явной политики организации/установки и разрешённого пользователем режима. Поддерживается локальный адаптер без облачной зависимости.
12. Контроллеры и станции продолжают автономную работу при отключении модели, AI Gateway или интернета.

## 5. Жизненный цикл AI Change Set

REQUESTED → PROPOSED → PREVIEWED → VALIDATED → APPROVED → APPLIED.

Дополнительные конечные состояния: REJECTED, STALE, EXPIRED, VALIDATION_FAILED, APPLY_FAILED.

- PROPOSED — модель сформировала типизированное предложение, ничего не изменено.
- PREVIEWED — доменные сервисы построили diff и перечень последствий.
- VALIDATED — Rust-валидаторы проверили предложение на указанной ревизии.
- APPROVED — инженер подтвердил точный hash Change Set после просмотра diff.
- APPLIED — штатный доменный сервис применил изменение транзакционно и вернул новую ревизию.
- STALE — expected revision больше не совпадает; повторная проверка обязательна.

Модель не может самостоятельно переводить Change Set в APPROVED или APPLIED. Сетевые изменения и deployment могут требовать отдельного подтверждения/двойного согласования согласно политике безопасности.

## 6. Контекст и evidence

Каждое утверждение, влияющее на инженерное решение, должно ссылаться на evidence: Point ID, Device ID, Network Interface ID, FBD block/connection ID, alarm/event ID, временной интервал истории или документ/страницу/фрагмент.

Контекст включает качество и свежесть online данных, источник, timestamp, station, Artifact ID/Generation и revision. Отсутствующие/устаревшие данные не подменяются предположениями.

### Масштабирование Point Context

- Количество Point в System Project/Station не ограничивается размером AI-запроса или batch API; допустимый объём определяется ресурсами, политикой хранения и производительностью конкретной установки, а не фиксированным лимитом 256.
- `StationRuntimeControlClient::point_snapshots` — bounded owner-queue API для явно выбранных Point ID: один пакет содержит не более 256 точек. `point_snapshot_page` собирает страницу до 4 096 выбранных ID из нескольких owner turns с общим timeout и проверкой неизменности Station ID/Generation/Runtime state. 4 096 — предел страницы одного запроса, не проекта, станции, оборудования или ИТП.
- Большие выборки AI Context Builder обязан читать последовательными страницами/пакетами, с лимитами общего объёма, времени и частоты. Никаких неограниченных dump-запросов из Runtime.
- Каждый пакет возвращает авторитетные Station ID, Generation и Runtime state вместе со значениями. Сборка многопакетного контекста обязана проверять идентичность станции и Generation между пакетами; при смене Generation контекст считается несогласованным и пересобирается.
- Для значений сохраняются Quality, source, sequence и timestamps. Нельзя выдавать отсутствующее значение за ноль, Good quality или актуальное значение; freshness вычисляется только по явной политике и доступным timestamp.
- Чтение контекста не должно блокировать FBD Scheduler, циклы опроса и Command Engine. Для крупных систем приоритет у bounded work, back-pressure и отмены, а не у максимального размера одного пакета.
- `PointClassRegistry::point_bindings()` и `point_binding()` предоставляют детерминированный read-only каталог привязок из уже проверенного Station Artifact; порядок стабилен (BTreeMap), источник/класс берутся из подписанного Manifest, а не из Worker payload.
- `VerifiedStationManifestSet` агрегирует несколько resolver-produced Worker Manifest в один Station-scoped каталог по точному Installation/Project/Station/Artifact Generation. Он сохраняет происхождение каждой точки (Driver Instance, Manifest ID, Source ID), отклоняет смешение станции/поколения, повторное владение Driver Instance, повторный Manifest ID и дублирующиеся Point ID; регистрация атомарна и каталог детерминирован.
- `VerifiedStationManifestSet` — только агрегатор уже проверенных данных, а не криптографический verifier. Его вход обязан поступать из `TrustedManifestResolver`; точный SHA-256 проверенного Manifest переносится в `ResolvedPointManifest` самим resolver, а не передаётся отдельным недоверенным аргументом.
- `seal_deployment_identity()` замораживает набор Worker Manifest и создаёт `StationDeploymentIdentity`: Installation/Project/Station/Generation плюс SHA-256 канонического набора, включающего ID драйвера, Manifest ID, проверенный digest и Point ID. После sealing добавление Manifest запрещено. Fingerprint не заменяет Ed25519 verification; он идентифицирует уже проверенный комплект.
- `StationRuntime::new_with_deployment_identity()` и `bind_deployment_identity()` закрепляют эту identity до запуска Runtime; повторная привязка другой identity и несовпадение Station/Generation отклоняются. `StationPointSnapshotBatch` переносит identity из owner Runtime, а multi-batch page отвергает её изменение между batch. `StationRuntimeNode` не активирует platform control endpoint без identity.
- `HostInstanceTable::sealed_station_manifest_set()` собирает полный набор из всех записей заданной Installation/Project/Station только после успешного manifest provisioning и Data Plane provisioning. Он сверяет stored provisioning digest с Manifest digest, WorkerScope и Generation; незапровиженный или quarantined Worker приводит к fail-closed отказу, а не к молчаливому исключению из набора. Полученный набор запечатывается в `StationDeploymentIdentity`.
- Размер агрегированного каталога ограничен явно: до 64 Worker Manifest на Station и до 262 144 Point bindings суммарно (64 × существующий лимит 4 096 Point IDs на Worker Manifest). `MAX_POINT_SNAPSHOT_PAGE = 4 096` остаётся лимитом одной выборки/page, а не общей ёмкостью Station; большие каталоги обходятся несколькими страницами.
- Production Host composition пока не собирает полный `VerifiedStationManifestSet` и не передаёт его sealed identity в создание Runtime. AI Gateway также ещё не подключён; поэтому identity sealing/binding API и fail-closed endpoint gate реализованы, но end-to-end deployment activation остаётся незавершённым.
- `VerifiedStationManifestSet::read_point_context()` добавляет read-only мост от проверенного каталога к `StationRuntimeControlClient::point_snapshot_page()`: выборка ограничена известными Point ID, читается через Runtime owner queue, проверяются Station ID/Generation, порядок и полнота ответа, Source ID и Generation каждого существующего значения. Отсутствующее значение остаётся `None`; Quality, sequence и timestamps сохраняются без нормализации. Это не AI Gateway и не команда управления.
- `ExecutionTarget::ControllerStation { controller_id, station_id }` — явная связь Controller Application с единственным Station ID в каноническом System Project. Валидация запрещает повторное назначение одного controller_id или station_id. Старый `Controller { controller_id }` сохраняется для совместимости, но не подтверждает Station identity.
- Station-scoped AI context допускается только при точном совпадении station_id с `ControllerStation`; при несовпадении возвращается `StationNotFound`. `target_id`, если указан, дополнительно проверяется против controller_id. Неявной привязки по имени/папке/Worker данным нет.
- Отбор выполняется по задаче и инженерной структуре (System/Equipment/Point, связи FBD, теги и пользовательский выбор). Модель получает релевантную выборку, а не все точки объекта по умолчанию.

Секреты, private keys, passwords, session tokens и credential payloads никогда не включаются в контекст модели, audit prompt или Change Set.

## 7. Доменные API и ответственность

| Домен | Разрешённый AI путь | Кто авторитетен |
|---|---|---|
| Сеть | Read-only inventory/diagnostics; proposal сетевого изменения | Rust Network Engineering services + policy |
| Discovery/драйверы | Объяснение подтверждённых данных, proposal классификации/импорта | Driver/Discovery services |
| FBD | Proposal graph changes, объяснение, диагностика | Rust Engineering Core / Compiler |
| Графика | Proposal symbol/binding changes | Graphics/Binding service |
| Аварии/тренды | Read-only analysis с evidence | Alarm/History/Point services |
| Документы | Извлечение с источниками и review | Document service + reviewer |
| Deployment | Объяснение и подготовка плана | Deployment Manager; отдельное approval |

Ни один AI endpoint не должен быть альтернативным write path в обход доменного сервиса.

## 8. Размещение и отказоустойчивость

AI Gateway и Model Adapter размещаются на инженерной станции/SCADA host либо на выделенном сервере. Будущий Linux controller не зависит от них и не обязан содержать AI runtime. Сетевые и FBD engineering API остаются полезными без AI.

Для внешних моделей обязательны egress policy, provider allow-list, tenant/data policy, timeout, retry budget и circuit breaker. Локальная модель — опциональная реализация того же интерфейса. Выбор модели не меняет детерминированные правила компиляции, исполнения и безопасности.

## 9. Этапы реализации

1. **Foundation:** ADR и Rust request/scope/capability/evidence/change-set/approval contracts — SPECIFIED и IMPLEMENTED. Добавлен read-only Project Context Builder и загрузчик из Durable Project Store с проверкой Project/Application revisions, bounded FBD graph context и evidence для Project/Application/Block/Connection. В Station Runtime добавлен bounded пакетный Point Snapshot API (до 256 явно выбранных точек за вызов) с owner-queue исполнением и согласованными Station ID/Generation/Runtime state; Windows/Linux Rust Supervisor CI прошёл на коммите `9d0928470033a238d1d30dc440391b5fec129954`. Runtime point page API и read-only перечисление Point bindings из проверенного Manifest реализованы; exact-head CI для новых изменений ожидает завершения. Явная модельная связь Station ↔ Controller Application и fail-closed station-scoped Project Context реализованы; exact-head CI ожидает завершения. Runtime-side read-only Point Context Builder реализован; sealed Station Deployment Identity с manifest-set fingerprint, one-way Runtime binding, identity-bearing owner snapshots и fail-closed Station Runtime Node gate реализованы. HostInstanceTable умеет собирать и seal-ить полный проверенный набор Worker Manifest; остаётся подключить этот вызов в production Host lifecycle перед созданием/активацией `StationRuntime`. AI Gateway adapter и постраничный обход каталога свыше 4 096 точек ещё не реализованы.
2. **Read-only integration (следом):** реальные источники Network Inventory, Discovery, Point Catalog, alarms/history и documents; evidence references; provider adapter behind interface. Эти источники нельзя имитировать: каждый подключается после появления авторитетного Rust domain API.
3. **FBD copilot:** предложения типизированных graph edits, preview, compiler validation, тесты и объяснения.
4. **Network assistant:** read-only diagnostics и затем строго ограниченные сетевые proposals с recovery plan.
5. **Document/design assistant:** извлечение спецификаций и проверяемое создание черновиков.
6. **Controlled application:** approval, transactional domain apply, audit и rollback там, где домен это поддерживает.
7. **Acceptance:** security review, prompt-injection tests, provider failure, stale context, permission isolation, network loss/recovery, Windows/Linux CI и полевые проверки.

## 10. Критерии приёмки

- Можно отключить/заменить модель без изменения Rust Engineering Core и Station Runtime.
- Ни одна AI операция не изменяет объект без доменного API, проверки ревизий и требуемого approval.
- Нет прямого пути от модели к Worker, Runtime или физической команде.
- Любой AI Change Set воспроизводимо показывает точный diff и scope.
- Устаревшее предложение отклоняется.
- Все значимые утверждения имеют evidence или явно помечены как гипотеза.
- RBAC, audit, секреты и локальная автономность сохраняются при отказе модели.
- Rust Compiler и доменные сервисы остаются единственным источником истины.

**Текущий статус:** SPECIFIED — архитектура и границы безопасности. IMPLEMENTED — provider-neutral Rust contracts и read-only context loader для сохранённого System Project/FBD. TESTED — unit tests добавлены, exact-head CI pending. NOT IMPLEMENTED — AI Gateway runtime, model adapter, UI, network/discovery/point/alarm/document context adapters, Tool Registry, preview/approval persistence и применение Change Set. ACCEPTED — NO; полноценный AI Assistant не готов.
