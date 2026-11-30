# Реестр переходных и устаревающих реализаций AVIC

Дата фиксации: 2026-11-30  
Основание: архитектурное решение DEV342 и спецификация DEV343.

> **ВАЖНО ДЛЯ ВСЕХ СЛЕДУЮЩИХ DEV:** наличие кода в репозитории не означает, что он является целевой архитектурой. Перед расширением runtime/driver/deployment путей сверяться с этим реестром. Не добавлять новые производственные функции в реализации со статусом LEGACY / TRANSITIONAL. Не удалять их до parity, миграции, acceptance и отдельного решения об удалении.

## Статусы

- **LEGACY / TRANSITIONAL — NOT TARGET:** существует в текущем коде, временно сохраняется для совместимости/миграции; не развивать как конечный production-механизм.
- **CURRENT — LIMITED SCOPE:** действующая функция с намеренно ограниченной ответственностью; не расширять за пределы указанного контракта.
- **TARGET:** целевая архитектурная реализация, которая ещё может требовать отдельной разработки.

## Реестр

| Текущий код | Статус | Что он реально делает сейчас | Целевой владелец / действие |
|---|---|---|---|
| `avic_core/runtime/fbd_execution.py::FBDExecutionService` | LEGACY / TRANSITIONAL — NOT PRODUCTION | Python thread per strategy, cyclic FBD evaluation, virtual read-only FBD points; запрещает field writes | Rust Station Runtime. Не добавлять production scheduler, cross-FBD coordination или field control сюда. Оставить временно для engineering simulation/test oracle; отключить на Station только после Rust parity и acceptance |
| `avic_core/points/runtime.py::PointRuntimeService` | LEGACY / TRANSITIONAL — NOT TARGET AUTHORITY | In-process Python point value/quality persistence, subscriptions, driver sample publication и FBD virtual point publication | Rust Station Point/Signal Runtime. Не добавлять новые production ownership responsibilities. Вводить explicit driver ingress contract и эксклюзивный cutover; не допускать двух publishers на один production point |
| `avic_core/runtime/manager.py::RuntimeManager` | LEGACY / TRANSITIONAL — LIMITED FACADE | Lifecycle state/generation и optional hooks; не является FBD engine и не supervises worker processes | Rust Station Runtime владеет исполнением Station; Rust Supervisor владеет процессами/Workers. Сохранять только необходимую control-plane/API совместимость, не превращать в ещё один runtime/supervisor |
| `avic_core/drivers/manager.py::DriverManagerService` | CURRENT — LIMITED SCOPE | Trusted driver catalog и persistent DriverInstance inventory; код прямо запрещает запуск драйверов и field I/O | Сохранить как engineering/configuration plane. Не добавлять сюда subprocess/Popen, restart loops, polling, socket ownership или второй process supervisor. Запуск и recovery Workers — Rust Supervisor |
| `avic_core/transfer/station.py::StationTransferManager` | CURRENT — LIMITED SCOPE | `AVIC_STATION_PACKAGE v1` — перенос инженерной конфигурации; импорт не активирует Station | Сохранить как Engineering Transfer. Не переименовывать его в Deployment Package и не добавлять активацию/исполнение. Отдельный signed Deployment Package использует Manifest/Capabilities из DEV343 |

## Запрещённые действия

1. Не подключать Python FBDExecutionService как production controller runtime и не создавать гибридную цепочку, где часть одного графа исполняет Python, часть Rust.
2. Не оставлять автоматический Python fallback при недоступности Rust Station Runtime.
3. Не разрешать параллельную публикацию одного production point из Python PointRuntimeService и Rust Point/Signal Runtime.
4. Не создавать в Python DriverManager или адаптерах второй механизм spawn/restart C Workers после передачи ownership Rust Supervisor.
5. Не использовать RuntimeManager как замену Rust Station Runtime или Rust Supervisor.
6. Не смешивать Engineering Transfer Package с подписанным Deployment Package.
7. Не удалять legacy code только по факту наличия нового интерфейса. Требуются migration plan, feature parity, failure/security tests, observable cutover, rollback plan и подтверждённая эксплуатационная готовность.

## Условия вывода из эксплуатации

Для каждой строки LEGACY / TRANSITIONAL обязательны:
- список потребителей и production call sites;
- parity matrix и differential tests;
- явный owner/generation/fencing на время миграции;
- тесты отказов, рестарта, потери связи и восстановления;
- подтверждение отсутствия скрытого fallback и двойного исполнения;
- документация миграции и release note;
- отдельный PR на отключение/удаление после принятия целевой реализации.

## Архитектурная истина

- Python AVIC Core / Workbench — engineering/admin control plane.
- Rust Supervisor — process/worker lifecycle owner.
- C Workers или поддерживаемые native Rust drivers — protocol acquisition.
- Rust Station Runtime — единственный production owner FBD execution, Station Point/Signal Runtime, quality/state, inter-graph scheduling и command ownership.
- Server Station и Controller Station используют одну каноническую FBD семантику и один Rust execution engine с проверкой target capabilities.

См. также:
- `AVIC_STATION_ARCHITECTURE_NIAGARA_ALIGNMENT_DEV342_RU.md`
- `AVIC_STATION_MANIFEST_CAPABILITIES_DEV343_RU.md`


## 9. Обязательная политика реализации драйверов (DEV343 amendment)

Это решение владельца AVIC от 30.11.2026 и обязательное ограничение для всех следующих DEV.

### 9.1. Целевая матрица реализации

| Протокол / драйвер | Целевая реализация | Статус текущего кода и миграции |
|---|---|---|
| BACnet/IP | C Worker | C Worker существует; запуск и process/recovery ownership ещё переходно находятся в Python NativeDriverWorker/adapters |
| Modbus TCP/RTU | C Worker | C Worker существует; запуск и process/recovery ownership ещё переходно находятся в Python NativeDriverWorker/adapters |
| MQTT | C Worker | C Worker существует; запуск и process/recovery ownership ещё переходно находятся в Python NativeDriverWorker/adapters |
| KNX | Исключение: Python/XKNX integration | Сохраняется отдельной реализацией; не включать в C Worker migration без нового архитектурного решения |

**Правило:** все AVIC protocol drivers реализуются как C Workers, кроме KNX. Это не означает, что весь текущий lifecycle уже перенесён в Rust: на дату аудита C Worker процессы ещё запускаются через Python NativeDriverWorker, а adapter-level recovery частично дублирует перезапуск. Перенос process ownership в Rust Supervisor не завершён.

### 9.2. Что помечается как переходное

- `NativeDriverWorker`: LEGACY / TRANSITIONAL PROCESS LAUNCHER — NOT TARGET OWNER. Пока сохраняется для совместимости C Workers; после полной миграции запуск, stdin/stdout/stderr, process tree и shutdown принадлежат Rust Runtime Host/Supervisor.
- `NativeWorkerPointAdapter` и Modbus adapter recovery `_ensure_worker_available()`: LEGACY / TRANSITIONAL. Запросы/преобразование/публикация могут сохраняться до согласованного cutover, но adapter не должен оставаться владельцем spawn/restart/backoff.
- `BacnetCWorkerPointAdapter`: LEGACY / TRANSITIONAL RECOVERY. Per-device worker isolation key `(host, UDP port, device instance)` и независимые generations должны быть сохранены; recovery decisions переходят Rust Supervisor.
- `MqttCWorkerPointAdapter`: LEGACY / TRANSITIONAL RECOVERY. Adapter restart loop, health probe и backoff не должны конкурировать с Rust Supervisor; protocol session reconnect остаётся ответственностью C Worker.
- `DriverManagerService`: CURRENT — ENGINEERING CATALOG/INVENTORY ONLY. Не создавать Python protocol implementations, subprocess launchers, polling loops или recovery owners.
- KNX/XKNX: EXPLICIT EXCEPTION. Не переименовывать его в C Worker и не пытаться мигрировать автоматически.

### 9.3. Обязательные ограничения

1. Новые production драйверы (кроме KNX) создаются как C Worker; не создавать Python альтернативы или fallback.
2. C Worker protocol semantics не смешивать с Host Control IPC и Station Protocol.
3. Rust Supervisor — единственный владелец C Worker process lifecycle, restart, watchdog, quarantine и generation fencing.
4. Python Driver Manager — каталог, конфигурация, inventory и инженерные операции; не процессный supervisor.
5. Python adapters до cutover могут быть только явно помеченным переходным compatibility layer; не добавлять им новые recovery policy.
6. Сохранить изоляцию: Modbus/MQTT — один Worker на DriverInstance; BACnet — Worker на device key (host, UDP port, device instance), пока измерения не докажут необходимость изменения.
7. Мигрировать по одному протоколу с parity и fault acceptance: Modbus TCP/RTU → BACnet/IP → MQTT. KNX вне этой очереди.
8. Не объявлять драйвер мигрированным, пока Rust Host действительно запускает его C Worker, переживает рестарт Python Core, исключает дубликаты/осиротевшие процессы и проходит Linux/Windows acceptance.

### 9.4. Ссылка на фактический аудит

DEV340-A зафиксировал, что NativeDriverWorker использует `subprocess.Popen`, владеет pipes/reader threads/shutdown, а Modbus/BACnet/MQTT adapters содержат собственные restart/recovery механизмы. Это аудит реального текущего поведения, а не утверждение о завершённой Rust миграции. См. PR #62 и `DRIVER_MANAGER_RUST_SUPERVISOR_MIGRATION_DEV340_RU.md`.


## 10. FBD component registry — статическая реализация не является целевой (DEV344)

Аудит DEV344 установил, что FBDService.BLOCKS в avic_core/logic_fbd.py — статический Python dictionary, используемый для проверки LogicNode, публикации library, разрешения портов и Python simulation dispatch. FBD Studio compiler также ограничивает типы поддерживаемым набором; неизвестный PID_LOOP отклоняется тестом DEV95.

**Статический словарь и Python dispatch — LEGACY / TRANSITIONAL, NOT THE TARGET COMPONENT PLATFORM.**

Запрещено:
1. считать добавление записи в FBDService.BLOCKS полноценным способом расширения production-библиотеки;
2. добавлять произвольные Python plugin entrypoints или Python fallback для production Station;
3. использовать Studio сохранение JSON как доказательство исполнимой семантики;
4. исполнять один и тот же production graph одновременно в Python и Rust.

Целевой владелец type resolution — версионируемый Component Type Registry; целевой исполнитель — Rust Station Runtime через поддерживаемый ABI. Составные блоки разворачиваются в canonical IR. Пакеты и версии фиксируются в project/deployment dependency lock и не удаляются, пока на них есть references.

Подробная обязательная спецификация: AVIC_FBD_COMPONENT_EXTENSION_ARCHITECTURE_DEV344_RU.md.
