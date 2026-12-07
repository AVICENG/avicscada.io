# ADR: Полное удаление Python — HTML/JavaScript Workbench + Rust Platform + C Workers

Статус: ACCEPTED ARCHITECTURE / MIGRATION NOT COMPLETE  
Область: AVIC Core, Engineering Workbench, Station Runtime, drivers, build/test/deployment.

## 1. Обязательное целевое состояние

Python не является частью поставляемого AVIC продукта. Целевая цепочка:

`HTML/CSS/JavaScript Workbench → Rust HTTP Host / Engineering API → Rust Engineering Core + Supervisor + Station Runtime → C protocol Workers → field devices`.

- HTML/CSS/JavaScript отвечает только за браузерное представление и пользовательские действия через типизированный API.
- Rust владеет канонической моделью, проектами/станциями, инженерными сервисами, компиляцией, FBD, командами, тревогами, архивами, расписаниями, безопасностью, развёртыванием, HTTP Host и жизненным циклом процессов.
- C Workers выполняют протокольный ввод-вывод; их жизненным циклом владеет только Rust Supervisor.
- Python не остаётся runtime, fallback, API host, compiler, scheduler, UI server или обязательной частью installer.
- KNX также следует общей политике C Worker; исключение Python-адаптера не допускается.
- Старые Python-модули могут временно оставаться только как явно помеченный migration legacy. Они не должны получать новые функции и не должны быть обязательным путём исполнения целевого продукта.

## 2. Инвентаризация текущей ветки

Снимок Git tree на момент подготовки ADR: 1 506 путей, 383 файла `.py` / `.pyi`:

| Область | Количество | План |
|---|---:|---|
| `avic_core/` | 129 | Функциональная миграция в Rust Core / API / Station Runtime или HTML/JS UI |
| `build/` | 103 | Разобрать генераторы, сборочные скрипты и артефакты; заменить на Rust/CMake/системные build tools |
| `tests/` | 139 | Перенести критические проверки в Rust/C/JS; сохранить регрессионное покрытие до удаления Python-тестов |
| `tools/` | 12 | Заменить инженерные и release-инструменты на Rust/JS/стандартные средства сборки |
| **Всего** | **383** | **Не удалять массово до функциональной замены** |

Это инвентарный снимок конкретной ревизии, а не утверждение о текущем состоянии всех последующих веток. Перед каждой волной удаления перечень необходимо пересканировать.

## 3. Порядок миграции

### Волна A — границы исполнения и запрет расширения legacy
1. Установить Rust Host/API как единственную целевую серверную точку входа.
2. Зафиксировать контракты между браузером, Rust Host, Rust Runtime и C Workers.
3. Запретить новые Python endpoints, services, drivers, schedulers, FBD execution paths и UI pages.
4. Пометить legacy entrypoints и зависимости; обеспечить наблюдаемость всех оставшихся вызовов.

### Волна B — перенос критического поведения
1. Каноническая модель, Project/Station Store, конфигурация и миграции.
2. Driver Registry, C Worker lifecycle, Supervisor, AVWK/AVAQ, discovery/import.
3. Point/Signal Runtime, FBD compiler/scheduler, Command Engine и interlocks.
4. Alarm/event journal, history/trends, schedules, notifications, audit, licensing, RBAC.
5. Deployment, backup/restore, health/resource monitoring и diagnostics.

Каждый слой переносится с сохранением контракта, миграцией данных и регрессионными тестами. Нельзя оставлять Python fallback при ошибке Rust.

### Волна C — HTML/JavaScript Workbench
1. Перенести меню, дерево проекта/станции/сети/драйверов/контроллеров/точек, инспекторы и контекстные меню.
2. Перенести FBD editor, graphics/mimic editor, trends, schedules, alarms/events, history и commissioning flows.
3. Все операции идут через Rust API; браузер не становится хранилищем канонической модели или владельцем runtime-состояния.
4. Проверить каждый пункт меню, контекстное действие, путь создания/редактирования/удаления и восстановление после перезагрузки.

### Волна D — удаление Python
1. Удалить старые Python launchers, subprocess orchestration и серверные entrypoints после переключения и тестов.
2. Удалить Python runtime/dependencies из installer, production package, service definitions и deployment manifests.
3. Заменить Python build/release scripts и генераторы.
4. Перенести или заменить тесты; после достижения эквивалентного покрытия удалить Python test suite и dev dependencies.
5. Удалить `avic_core/` и оставшиеся Python-исходники только после подтверждения отсутствия production/import/build/test ссылок.
6. Проверить чистую сборку и запуск на Windows без установленного Python.

## 4. Gates для удаления каждого модуля

Модуль можно удалить только при выполнении всех условий:
- Rust или HTML/JS замена существует и включена в основной путь исполнения.
- Контракт входов/выходов и формат сохранённых данных задокументирован.
- Существующие проекты/конфигурации проходят миграцию без потери данных.
- Есть unit, integration и regression tests для критического поведения.
- Нет runtime import, subprocess, packaging, service, CI или installer зависимости от удаляемого Python-кода.
- На Windows выполнены clean-build, install, start, upgrade и uninstall проверки.
- Legacy-маршрут выключен; fallback на Python отсутствует.
- Удаление оформлено отдельным небольшим изменением с проверяемым diff.

## 5. Release acceptance: Python-free product

Release нельзя объявлять Python-free, пока не подтверждено всё перечисленное:
- В production source/package нет Python runtime, обязательных `.py` модулей и Python-зависимостей.
- Ни один production service/process не запускает Python.
- Engineering Workbench и все серверные API работают через Rust Host.
- Все protocol workers — C, под управлением Rust Supervisor.
- Build, install, update, recovery и diagnostics не требуют Python.
- CI включает проверку отсутствия Python в production artifact и сканирование запрещённых entrypoints/dependencies.
- Полный набор тестов заменён и проходит без Python.
- Чистая Windows-машина без Python успешно устанавливает и запускает AVIC.
- Edge target проходит тот же контракт и HIL qualification; ограничения ресурсов сообщаются явно, функции не подменяются Python.

## 6. Текущий статус

- Архитектурное решение о полном удалении Python: **ACCEPTED**.
- Инвентаризация файлов текущей ревизии: **RECORDED**.
- Массовое удаление Python: **NOT STARTED / NOT SAFE**.
- Полная функциональная замена `avic_core`: **NOT COMPLETE**.
- HTML/JS Workbench parity: **NOT COMPLETE**.
- Python-free Windows package acceptance: **NOT TESTED**.

Этот ADR запрещает считать миграцию завершённой только потому, что интерфейс уже HTML. Python должен быть удалён из всей поставляемой системы, включая build, tests/dev dependencies и installer, с доказанной заменой поведения.

## 7. Подтверждённое состояние Workbench Host в этой ревизии

Проверка исходников показала, что текущая точка запуска Workbench всё ещё Python:

- `avic_core/ui/app.py` импортирует FastAPI/Pydantic и собирает UI API из Python-сервисов.
- `avic_core/ui/__main__.py` предоставляет запуск через `python -m avic_core.ui`.
- `pyproject.toml` содержит optional HTTP dependencies `fastapi` и `uvicorn`; dev extra также устанавливает их.
- `avic_core/ui/static/` уже содержит HTML/JavaScript presentation assets, но это ещё не означает, что серверная часть стала Rust.
- В текущих `rust/avic-system-runtime/Cargo.toml` и `rust/avic-engineering-core/Cargo.toml` пока нет HTTP server framework/dependency. Следовательно, полноценный Rust HTTP Host в этой ревизии не подтверждён.

**Первый обязательный Python-removal implementation gate:** реализовать Rust HTTP Host с same-origin serving для HTML/JS assets, authenticated typed Engineering API, session/RBAC/CSRF/write-audit boundaries и подключением к Rust Engineering Core/Station Runtime. Перенести API по доменам, проверить UI workflow parity и только затем отключать FastAPI/Uvicorn launcher. Не создавать параллельный Python API и не оставлять Python fallback.

Удаление `fastapi`/`uvicorn` из `pyproject.toml` до появления и проверки Rust Host запрещено: это не удалит зависимость по-настоящему, а просто сломает текущий Workbench entrypoint.


## 8. Первый исполняемый Rust HTTP Host slice

В PR #186 добавлен отдельный crate `rust/avic-http-host`. Это первый исполняемый шаг миграции, а не заявление о завершённом переносе Workbench.

**Реализовано в исходниках:**
- Axum/Tokio HTTP process с graceful shutdown.
- Раздача существующих `avic_core/ui/static/` HTML/CSS/JavaScript assets через тот же origin.
- Read-only `GET /api/v1/health`, явно возвращающий `engineering_api: not-yet-migrated` и `python_fallback: false`.
- Bind guard: до реализации authenticated session boundary разрешён только IPv4/IPv6 loopback; внешний bind отклоняется.
- Базовые response headers: `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`, `Cache-Control: no-store`.
- Unit tests на loopback enforcement, health response и serving index.html.
- Отдельный CI job на Linux и Windows: fmt, tests, Clippy.

**Ограничения этого increment:**
- Rust Host пока не подключён к Engineering Core / Project Store / Station Runtime.
- Sessions, authentication, RBAC, CSRF, audit и typed domain API ещё не реализованы.
- Никакие write/command/driver endpoints не открыты.
- Host пока не заменяет production entrypoint и не включён в installer/service.
- FastAPI/Uvicorn и Python остаются временным действующим Workbench путём; их удаление сейчас запрещено.
- Новый crate считается IMPLEMENTED как изолированный HTTP/static-host slice; TESTED — только после зелёных Linux и Windows CI jobs; ACCEPTED как замена Workbench — NO.

**Следующая обязательная последовательность:** Rust session/auth boundary → typed read-only Project/Station API на Rust Store → write API с CSRF/RBAC/audit → миграция доменных сервисов и UI workflows → переключение launcher/installer → clean Windows Python-free acceptance. AVAQ provisioning and C Worker migration continue as separate runtime integration work; HTTP Host must not become an AVWK/AVAQ telemetry proxy.

## 9. Второй исполняемый slice: fail-closed browser security boundary

В `rust/avic-http-host/src/security.rs` добавлен Host-side контракт `SessionVerifier` и middleware для `/api/v1/*`.

- Идентичность пользователя и права берутся только из результата доверенного Host-side verifier, а не из JSON/body/заголовков с произвольными claims.
- Default router использует `DenyAllSessions`: пока production session store/verifier не подключён, доступ к Engineering API закрыт.
- Разделены `api:read` и `api:write`.
- Для изменяющих методов обязательны точное same-origin сравнение Origin/Host и session-bound `X-Avic-CSRF`; сравнение CSRF выполняется constant-time.
- Повторная/некорректная session cookie отклоняется.
- За прохождением middleware пока следует только `501 engineering_api_not_migrated`; ни один инженерный write/command endpoint не открыт.

Это **IMPLEMENTED security gate**, но не полноценная аутентификация и не production login: нет credential store/password verification, выпуска и ротации cookie, долговременного session store, expiry/revocation, role mapping и audit persistence. Поэтому не включать сетевой bind и не удалять существующий Workbench до реализации этих частей. Проверки должны быть подтверждены CI Linux + Windows; до зелёного результата статус TESTED не присваивать.
