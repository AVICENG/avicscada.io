# AVIC — единая матрица соответствия Niagara 5

**Статус:** первичный доказательный baseline текущей ветки `main`  
**Проверенный HEAD:** `8eb57f4cdfb8e0074e5a1bb6cbdd23f435eeab01`  
**Дата аудита:** 2026-12-08  
**Архитектурный target:** HTML/JavaScript Workbench + Rust Engineering Core + Rust Supervisor + Rust Station Runtime + C Protocol Workers.  
**Эталон:** Niagara 5; IQVISION manuals и предоставленные материалы используются как функциональные reference, не как доказательство реализации.

## 1. Методика расчёта готовности

Каждая область оценивается по трём независимым измерениям:

- **F — Functional:** работающая функциональность, подтверждённая исходным кодом в текущем `main`.
- **I — Integration:** интеграция с соседними слоями через действующий контракт и проверенный end-to-end сценарий.
- **A — Acceptance:** успешные автоматические и пользовательские acceptance-проверки на точном HEAD и целевых ОС.

**Итог = F × 0,40 + I × 0,30 + A × 0,30.** Значения округляются до целого процента. Тестовый исходник без фактического запуска не повышает A. Draft PR, архитектурный документ, макет или код вне `main` не повышает готовность текущей ветки. Ноль означает, что реализация в проверенном `main` не обнаружена, а не что функция технически невозможна.

## 2. Главная матрица — 15 областей

| № | Область Niagara 5 | F | I | A | Итог | Подтверждение в main / основной разрыв |
|---:|---|---:|---:|---:|---:|---|
| 1 | Workbench | 12% | 0% | 0% | **5%** | Существуют HTML-страницы Workbench; новый Rust-hosted Niagara Workbench, защищённый API и полный UX acceptance не подтверждены |
| 2 | Project & Station Management | 0% | 0% | 0% | **0%** | Нет подтверждённого Rust Project/Station Store и полного lifecycle в main |
| 3 | Network & Driver Engineering | 5% | 0% | 0% | **2%** | Есть BACnet acquisition contract slice; нет подтверждённого полного Driver Manager, discovery/import и сквозной интеграции |
| 4 | Device & Point Management | 0% | 0% | 0% | **0%** | Канонический Rust Device/Point model и live tree integration в main не подтверждены |
| 5 | FBD Engineering | 0% | 0% | 0% | **0%** | HTML-страница Logic не доказывает Rust FBD model/compiler/runtime и deployment |
| 6 | Graphics & Visualization | 20% | 0% | 0% | **8%** | Сохранены SVG/HVAC assets и HTML graphics page; bindings, редактор и runtime rendering не приняты сквозным тестом |
| 7 | Alarm & Event Management | 0% | 0% | 0% | **0%** | Реализация Alarm/Event services в текущем main не подтверждена |
| 8 | History, Trends & Reporting | 0% | 0% | 0% | **0%** | Historian, archive, query и trend acceptance в main не подтверждены |
| 9 | Scheduling & Automation | 0% | 0% | 0% | **0%** | Rust scheduler, calendars и Command Ownership integration в main не подтверждены |
| 10 | User & Role Management | 10% | 0% | 0% | **4%** | Есть начальные Rust security/session primitives; законченные users/groups/roles и RBAC enforcement по всем ресурсам не подтверждены |
| 11 | Security & Certificate Management | 10% | 0% | 0% | **4%** | Есть Argon2/session/CSRF primitives; HTTP enforcement, полный SecretStore composition, certificates и security acceptance не подтверждены |
| 12 | License Management | 0% | 0% | 0% | **0%** | Host-ID signed licensing и entitlements в main не подтверждены |
| 13 | Platform & Software Management | 0% | 0% | 0% | **0%** | Platform Manager, signed module/package lifecycle и updates в main не подтверждены |
| 14 | Backup, Diagnostics & System Monitoring | 0% | 0% | 0% | **0%** | Подтверждённые backup/restore drills, diagnostics и system monitor в main не обнаружены |
| 15 | Deployment, Redundancy & Remote Management | 0% | 0% | 0% | **0%** | Supervisor/Station deployment, staged activation, fencing и HA acceptance в main не подтверждены |

## 3. Базовые архитектурные слои

| Слой | Состояние в main | Что реально найдено | Что блокирует повышение готовности |
|---|---|---|---|
| HTML/JavaScript Workbench | Partial | Статические HTML страницы и SVG библиотека | Новый UI shell, API-backed tree, editor actions, auth, browser E2E |
| Rust Engineering Core | Not implemented in main | Отдельный security crate source, без Cargo workspace в main | Project/Station model, repository, API, compiler, artifact pipeline, build |
| Rust Supervisor | Not implemented in main | Архитектурные требования; рабочие ветки и Draft PR | Полный lifecycle, process identity, watchdog, restart/fencing, exact-HEAD Windows/Linux CI |
| Rust Station Runtime | Not implemented in main | Архитектурные требования; рабочие ветки и Draft PR | Point/Signal Runtime, scheduler, FBD execution, command owner, IPC integration |
| C Workers | Initial slices only | BACnet/IP acquisition contract source/test; BACnet MS/TP CMake/test slice | Полные протокольные реализации, Supervisor lifecycle, bidirectional data/command path, acceptance |
| Worker Data/Control IPC | Not accepted in main | Документы и отдельные ветки SDK/worker work | Совместимый двунаправленный контракт, peer identity, generation fencing и интеграционные тесты |

**Build finding:** в дереве main не найдено `Cargo.toml` или `Cargo.lock`. Поэтому Rust source files в main нельзя считать собранным Rust workspace. Наличие отдельных CMakeLists также не доказывает успешную сборку C Workers.

## 4. Четыре базовых драйверных направления

| Драйвер | F | I | A | Итог | Состояние текущего main |
|---|---:|---:|---:|---:|---|
| BACnet/IP | 5% | 0% | 0% | **2%** | Есть C acquisition contract decoder/result builder и test source. Это контрактный срез, не полный BACnet/IP Worker |
| BACnet MS/TP | 2% | 0% | 0% | **1%** | Есть CMake/test bridge slice; полноценный MS/TP Worker source и acceptance не подтверждены |
| Modbus TCP | 0% | 0% | 0% | **0%** | Реализация в main не обнаружена; связанные PR остаются Draft |
| Modbus RTU | 0% | 0% | 0% | **0%** | Реализация в main не обнаружена; связанные PR остаются Draft |

Дополнительные протоколы KNX, SNMP, OPC UA и S7 не получают readiness credit по main без наличия реализации и acceptance. Python-based KNX/Modbus paths не являются допустимым target; KNX должен быть C Worker.

## 5. CI и интеграционный статус веток

Проверенные workflow runs относятся к конкретным Draft PR HEAD, а не к текущему main:

- PR #213, Rust-only migration: после заполнения обязательной архитектурной сверки повторный Architecture Gate прошёл. Rust-only Release Guard и Worker Data Plane SDK CI прошли. Rust Supervisor CI завершился failure из-за `cargo fmt --check` в Runtime, Engineering API, Engineering Host и Security Core; Engineering Core Linux/Windows jobs прошли. KNX CI, HTML5 Engineering Tree CI, SNMP CI и Modbus CI завершились failure; BACnet/IP CI был in progress в проверенном срезе.
- PR #212, HTML Workbench: исходная ветка содержала 391 Python-артефакт и 559 файлов сверх Rust-only ветки. Ветка перепривязана к чистому HEAD PR #213; сохранены только два целевых изменения Workbench (Rust API route и `workbench.html`). Новый HEAD: `5d03b48705a213933ef177825d12fc34d7e6d2bf`; дерево: 822 файла, Python source/bytecode/wheels/manifests отсутствуют. Повторный Architecture Gate прошёл; Worker Data Plane SDK и Rust-only Release Guard прошли; Rust Supervisor CI завершился failure из-за formatting checks; KNX C Worker CI завершился failure. PR остаётся Draft. Старые CI failures загрязнённого HEAD не переносятся на новый commit.
- PR #203, HTML5 Engineering Tree: HTML5 Engineering Tree CI и KNX CI прошли, Rust Supervisor CI и Core CI завершились failure.
- PR #201, Station Acquisition Plan: Core, BACnet/IP, Modbus и Rust Supervisor CI завершились failure; Worker Data Plane SDK и Architecture Gate прошли.

Эти PR не merged. Успешный отдельный job не делает всю ветку accepted. Точные результаты должны быть перепроверены на актуальном HEAD перед merge.

## 6. Обязательные зависимости следующей реализации

Порядок, без обхода архитектурных границ:

1. Rust workspace/build gate: manifests, Windows + Linux build, fmt, clippy, unit tests.
2. Rust Supervisor: единственный владелец C Worker process lifecycle, watchdog, READY/STOP/ACK, restart, quarantine и generation fencing.
3. Worker Data/Control IPC: один двунаправленный versioned contract для telemetry, command, ACK/NACK, readback и health; Supervisor не проксирует hot data.
4. Rust Station Runtime: Point/Signal Runtime и acquisition owner; quality/timestamps/sequence/generation.
5. C BACnet/IP и Modbus TCP/RTU Workers: реальный протокольный I/O, discovery, read/write, diagnostics, Windows/Linux acceptance.
6. End-to-end: C Worker → Station Runtime → Rust Engineering API → HTML tree; обратный command path только через Command Ownership.
7. Только затем расширять Niagara Workbench editors, FBD, graphics bindings и operational services.

## 7. Правила обновления матрицы

- После каждого PR/изменения обновлять только затронутые F/I/A показатели и зависимые строки.
- Ссылаться на точные commit SHA, исходники, workflow run и acceptance сценарии.
- Draft PR и неподтверждённый код учитывать в разделе рисков/работ, но не включать в итог main readiness.
- Не повышать A по наличию тестового файла; только по успешному запуску на exact HEAD.
- Не повышать I по наличию API или схемы без реального сквозного вызова.
- Не объявлять компонент ready, пока не выполнены Windows acceptance и Linux acceptance там, где заявлена кроссплатформенность.
- Не считать количество тестов самостоятельным показателем функциональной полноты.

**Итог аудита:** текущая ветка main — очищенная основа/набор начальных срезов, а не готовая Rust+C+HTML платформа. Основной следующий блокирующий этап — Rust workspace + Supervisor + двунаправленный Worker IPC + Station Runtime.


## Дополнение аудита Workbench — 2026-12-12

**Проверенный базовый commit main:** `90ed3baf858ae89194e52d1f416ab904efe78a6a`  
**Аудитная ветка:** `audit/niagara5-workbench-baseline`  
**PR:** https://github.com/AVICENG/avicscada.io/pull/265

### Найденная существующая UI-основа

В main уже присутствуют:
- `avic_core/ui/static/index.html` — основная оболочка и инженерное дерево.
- `logic.html` — FBD/Wiresheet.
- `pages.html` — редактор web pages.
- `graphics.html` — графический редактор.
- `repository.html` — repository страниц.
- SVG-библиотека HVAC/ITP.

Эти файлы сохраняются и развиваются на месте. Создавать параллельную Workbench-оболочку не требуется.

### Проверка серверной интеграции

Рекурсивное перечисление Git tree базового commit завершилось без truncation: 148 entries. В этом снимке найдены пять HTML UI-файлов, SVG-активы, три файла `avic-security-core` (Rust), небольшие C worker slices и документация. HTTP server/router/API implementation и application build manifest в этом снимке не обнаружены.

UI вызывает API, среди прочего:
- `/api/projects/tree`
- `/api/network/interfaces`
- `/api/alarms`, `/api/alarm-history`
- `/api/stations/{id}/schedules`
- `/api/stations/{id}/points/{id}/history`
- `/api/platform/catalog`
- `/api/engineering/points`

Без исходников server/router нельзя подтвердить, что эти маршруты зарегистрированы и связаны с реальными сервисами. Все end-to-end claims остаются unverified.

### Security boundary: точное состояние

Rust `avic-security-core` содержит Argon2id password verification, opaque session/CSRF token primitives, durable user/session store и transport-agnostic login service. Его собственные комментарии прямо относят trusted HTTP middleware, MFA, audit delivery, SecretStore composition и first-admin bootstrap к отдельным слоям. RBAC role/permission enforcement по HTTP-маршрутам этим кодом не подтверждён.

В аудитной ветке демонстрационный переключатель ролей заменён на `RBAC: НЕ ПОДКЛЮЧЁН`; это исключает ложное впечатление, что выбор роли ограничивает доступ. Это не реализация RBAC.

### Влияние на проценты готовности

Изменения PR #265 находятся вне `main`, поэтому **не повышают текущие проценты готовности main** по методике этой матрицы. UI geometry correction и source audit фиксируются как branch evidence; runtime/browser/API acceptance не запускались.

### Следующий обязательный gate

1. Определить фактический репозиторий/ветку, где находится Rust HTTP host и route composition, либо вернуть эти исходники в текущую рабочую сборку.
2. Сопоставить каждый UI API call с конкретным handler, service, authorization guard и integration test.
3. Только после этого подключать UI действия и проводить browser acceptance на работающей сборке.
4. Не считать локальный login service доказательством RBAC: роли, permissions, object scopes, HTTP middleware, CSRF/cookie/origin policy и audit должны быть соединены и протестированы сквозным сценарием.
