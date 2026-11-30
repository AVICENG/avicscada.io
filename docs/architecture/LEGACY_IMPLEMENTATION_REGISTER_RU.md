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
