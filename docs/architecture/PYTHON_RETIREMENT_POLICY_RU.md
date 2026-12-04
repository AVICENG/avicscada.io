# Политика сокращения и вывода Python из AVIC

**Статус:** обязательная политика миграции; Python не является целевой частью AVIC Runtime.

## 1. Цель

Сокращать Python по мере переноса ответственности в Rust Engineering Core, Rust Station Runtime и Rust Supervisor. Не создавать новые Python runtime-подсистемы и не дублировать в Python функции, уже закреплённые за Rust.

Целевая поставка должна запускать Station Runtime и C Workers на Linux Controller без Python interpreter, Python packages, Workbench, AI или cloud.

## 2. Жёсткая граница ответственности

| Область | Целевой владелец | Правило для Python |
|---|---|---|
| Каноническая модель Project/Station/FBD | Rust Engineering Core | Только временная совместимость/миграция |
| BlockType registry, типы, validator, compiler, IR, artifacts | Rust Engineering Core | Не развивать параллельную реализацию |
| FBD Scheduler и исполнение блоков | Rust Station Runtime | Python execution запрещён |
| Point/Signal Runtime, quality, generation | Rust Station Runtime | Python не владеет состоянием runtime |
| Команды, arbitration, leases, interlocks | Rust Command Gateway/Engine | Никаких обходных Python command paths |
| Процессы и lifecycle C Workers | Rust Supervisor | Не запускать Workers через Python subprocess |
| Протокольный I/O | Изолированные C Workers (KNX — отдельное утверждённое исключение до миграции) | Не добавлять Python protocol workers |
| Engineering UI | HTML5/JavaScript Workbench | Python допускается только как временный API/migration adapter |
| AI | Отдельный AI Assistant через Rust AI Gateway | Python не является обязательной зависимостью |

## 3. Первичный Python retirement inventory

Проверенные исходники на текущей ветке показывают следующие зоны миграции:

- `avic_core/logic_fbd.py`: содержит Python `FBDService`, собственный каталог блоков, модели графа и вычислительную/симуляционную логику. Считать legacy authoring/simulation implementation. Новые блоки и семантику добавлять в Rust type system/compiler; этот модуль не должен становиться production executor.
- `avic_core/logic_fbd_studio.py`: содержит Python persistence и validation для Studio graph. До появления Rust canonical model/API сохранять как migration adapter; после переключения Workbench перенести чтение/запись и validation в Rust, затем удалить Python service и связанные импорты.
- `avic_core/runtime/fbd_execution.py`: содержит локальный Python cyclic scheduler/evaluator, ThreadPoolExecutor, tick lifecycle и публикацию FBDExposedPoint в Python Point Runtime. `CoreApplication` создаёт его как `self.fbd_execution`; UI маршруты вызывают start/stop/status/tick_once. Это **действующий legacy execution path**, а не Rust Station Runtime и не production-accepted controller runtime. Не удалять до переноса FBD execution + point publication в Rust Station Runtime и переключения UI API.
- `CoreApplication.close()` содержит shutdown interlock: активные Python FBD стратегии блокируют остановку Core, поскольку execution owner пока находится в том же процессе. Этот interlock нельзя убирать, пока Rust не подтвердит ownership/lifecycle и безопасный stop/recovery.
- `avic_core/field_runtime/process.py` — отдельная Python process/IPC заготовка, но она не является доказательством, что FBD execution уже перенесён в независимый Field Runtime: текущий `CoreApplication` по-прежнему создаёт `FBDExecutionService(self)`. Перед удалением проверить и устранить этот разрыв.
- `avic_core/field_runtime/process.py` и связанный `field_runtime/agent.py`: отдельный Python subprocess/IPC process boundary. Не использовать как целевой Supervisor. Сначала обеспечить эквивалентный Rust production Host/Station Runtime lifecycle и E2E Windows/Linux, затем отключить launch path и удалить agent/process вместе с тестами и конфигурацией.
- Остальные Python services не удалять массово: классифицировать по владельцу ответственности и фактическим import/call sites. UI/API, миграционные инструменты и legacy persistence не равны runtime execution и требуют отдельного переключения потребителей.

Этот inventory является начальной проверкой, а не исчерпывающим аудитом всех импортов и точек запуска.

## 4. Порядок очистки

1. **Запретить расширение legacy:** новые FBD blocks, execution semantics, protocol I/O, process lifecycle, scheduler и point runtime не реализовывать в Python.
2. **Стабилизировать Rust contracts:** canonical IDs/schema, typed model, diagnostics, versioned APIs, artifact contract, Station Runtime interfaces.
3. **Перевести consumers:** Workbench и сервисы должны читать/изменять модель через Rust APIs; обеспечить импорт существующих проектов с сохранением ID, страниц, блоков, соединений, параметров и bindings.
4. **Dual-read / shadow validation:** сравнить результаты миграции и Rust validator на реальных проектах; расхождения фиксировать и исправлять, не скрывать.
5. **Переключить production path:** Rust становится единственным владельцем записи и исполнения; Python compatibility path явно отключён feature gate/config и не стартует в production.
6. **Удалить Python:** только после поиска всех imports, entry points, subprocess launches, API routes, tests, packaging/dependencies и подтверждения, что ни один поддерживаемый сценарий не зависит от удаляемого кода.

## 5. Обязательные условия удаления

Удаление Python модуля допускается только при выполнении всех условий:

- все production consumers переключены на Rust/HTML5;
- миграция старых проектов проверена на сохранность данных и round-trip;
- Rust tests и contract tests покрывают поведение удаляемого модуля;
- E2E проходит на Windows и Linux;
- Python module больше не импортируется и не запускается ни из CLI, ни из service/container, ни из deployment;
- удаление не ослабляет security, audit, fail-closed, fencing, generation или recovery;
- обновлены packaging, installer, documentation и dependency manifests;
- legacy код помечен как non-executing до физического удаления.

Нельзя удалять код только ради уменьшения количества файлов, если он ещё обслуживает production path. Нельзя оставлять два независимых источника истины.

## 6. Definition of Done для Python-free Controller

- Rust Supervisor и Station Runtime стартуют как самостоятельные native services.
- C Workers provisioned, authenticated, fenced и supervised Rust.
- FBD artifacts компилируются Rust Engineering Core и исполняются Rust Station Runtime.
- Points, quality, alarms, commands и histories обслуживаются целевыми Rust services.
- Python отсутствует в runtime image, service dependencies и startup path Controller.
- Workbench может быть удалённым HTML5 клиентом; его отсутствие не влияет на field control.
- Windows SCADA и Linux Controller используют один versioned Station Artifact/runtime contract.

## 7. Статусы

Не объявлять Python удалённым, пока он физически присутствует или используется. Для каждого компонента вести отдельно: `LEGACY`, `MIGRATING`, `SHADOW_VALIDATED`, `RUST_PRIMARY`, `REMOVED`. Статус `RUST_PRIMARY` означает, что production путь уже Rust, но Python compatibility code может ещё существовать. Только `REMOVED` означает полное удаление и проверку отсутствия imports/entry points.
