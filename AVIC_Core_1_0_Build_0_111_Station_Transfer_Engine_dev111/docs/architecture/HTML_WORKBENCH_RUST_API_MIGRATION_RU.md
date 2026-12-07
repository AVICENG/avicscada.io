# HTML Workbench → Rust API: первый контракт миграции

## Цель

Новый AVIC Engineering Workbench — HTML/CSS/JavaScript-клиент. Серверная модель, права, сохранение, компиляция, выполнение и команды принадлежат Rust. Python/FastAPI остаётся только временным legacy-контуром до переноса поведения и прохождения regression/parity gates.

## Что добавлено

GET /api/v1/workbench/manifest — read-only endpoint Rust HTTP Host, защищённый общей session middleware.

Ответ содержит:
- версию схемы и базовый путь /api/v1;
- идентификатор HTML5-клиента;
- явный python_fallback: false;
- список capability с честными статусами implemented, partial, not_migrated;
- владельца текущей реализации и пояснение по каждому домену.

Manifest не открывает инженерные операции, не обращается к Python и не подменяет API-модель. Он предназначен для того, чтобы HTML Workbench мог показывать доступность функций без ложного объявления незавершённых разделов готовыми.

## Текущее фактическое состояние

| Область | Статус | Примечание |
|---|---|---|
| Раздача HTML/CSS/JS из Rust Host | IMPLEMENTED | Используется существующая HTML оболочка |
| Health endpoint | IMPLEMENTED | Только liveness |
| Workbench capability manifest | IMPLEMENTED (код) | CI/компиляция текущего HEAD ещё должны подтвердить |
| Session verification middleware | IMPLEMENTED (базовый слой) | Полный login/logout и выдача browser cookie не готовы |
| Engineering Tree API | NOT MIGRATED | Старый FastAPI пока обслуживает legacy UI |
| Drivers / Discovery API | NOT MIGRATED | C Worker + Rust Runtime интеграция ещё не завершена |
| FBD authoring API | NOT MIGRATED | Runtime-примитивы не равны полноценному редакторному API |
| Alarms / History / Schedules | NOT MIGRATED | Нужны Rust domain services и parity tests |
| Graphics / Web Pages | NOT MIGRATED | HTML редакторы существуют, Rust persistence/bindings/publication ещё нет |
| Command API | NOT MIGRATED | Только Rust Command Engine; прямые обходы запрещены |

## Следующий этап

1. Зафиксировать OpenAPI/typed DTO для Project/Station/Engineering Tree: schema, errors, scopes, audit, paging и stable IDs.
2. Реализовать Rust read-only tree query поверх канонической Rust Project Store; не проксировать FastAPI.
3. Перевести HTML Workbench tree loader на /api/v1 с проверкой версии и capability.
4. Добавить контрактные тесты на пустой проект, несколько станций, сеть/канал/устройство/точку, scope denial, неизвестные ID и повреждённое хранилище.
5. Только после parity cutover переключать основной запуск на Rust Host. Python endpoints и regression tests сохранять до завершения миграции.

## Запреты и ограничения

- Не удалять FastAPI/Python, пока Rust не покрывает его фактическое поведение и данные.
- Не добавлять Python proxy/fallback в Rust Host.
- Не объявлять capability готовой только потому, что есть экран HTML.
- Discovery — observations/candidates; импорт — отдельное подтверждаемое действие.
- Все записи проходят Rust domain service, audit и scoped RBAC.
- Все команды — только через Rust Command Engine с authority/lease/arbitration/interlocks и физическим readback.
- Niagara 5 используется как ориентир полноты Workbench, но это не заявление о совпадении внутренних механизмов Niagara.

## Статус

- SPECIFIED: следующий контрактный шаг Engineering Tree и правила cutover.
- IMPLEMENTED: защищённый read-only capability manifest в Rust HTTP Host.
- TESTED: тесты добавлены; подтверждение CI для актуального HEAD ожидается.
- ACCEPTED: NO.


## Engineering Tree projection — следующий реализованный слой

Добавлен модуль `avic-engineering-core::engineering_tree`.

Он строит read-only DTO из канонических `SystemProject` и `StationModel`:
- Project → Application и явно привязанные Station;
- Station → Network → Protocol Channel → Device → Point;
- type-qualified stable node IDs (например, `station/<id>`, `point/<id>`), исходный object ID и parent ID;
- протокол, тип сети, тип значения и единицы — как конфигурационные атрибуты;
- никакие live values, команды, статусы Worker или выдуманные manufacturer/model не попадают в конфигурационное дерево.

Строгое поведение:
- каждый Station должен быть связан с проектом через явный `ControllerStation` target;
- неизвестная ссылка на Station, дублирующийся Station ID и непривязанный Station отклоняются;
- каждый Station проходит `StationModel::validate()`;
- лимит проекции — 500 000 узлов;
- сортировка Station по ID делает результат детерминированным.

Добавлены unit tests на полную иерархию, stable IDs, missing Station, unbound Station и duplicate Station.

**Граница:** это Core projection и тесты, а не HTTP endpoint и не UI cutover. Durable Station Store, scoped read API, endpoint `GET /api/v1/projects/{project_id}/tree`, HTML loader и Windows/Linux CI для нового кода ещё не реализованы/не подтверждены.

### Статус
- SPECIFIED: DTO и правила принадлежности Station.
- IMPLEMENTED: canonical tree projection + tests source.
- TESTED: pending CI; локальная Cargo сборка в этой среде не подтверждена.
- ACCEPTED: NO.
