# Реестр полного удаления Python из AVIC

**Нормативное решение:** конечный AVIC продукт, установщик, Engineering Workbench, Engineering Host, Station Runtime, Supervisor и производственные инструменты не должны требовать Python, запускать Python или поставлять Python-код.

Целевая архитектура: HTML5/CSS/JavaScript Workbench; Rust Engineering Host/Core/API/Security/Station Runtime/Supervisor; C protocol I/O Workers под управлением Rust Supervisor. Старый интерфейс и его серверная реализация не являются основой нового продукта.

## Текущее состояние ветки

- PR: https://github.com/AVICENG/avicscada.io/pull/213
- Branch: `feat/rust-only-python-removal-v1`
- Проверенный HEAD: `f2dedfe89145d776b96d7c4efc85c94eddc9928c`
- Исходная база: `feat/canonical-point-bindings-fbd-graphics-v1` (`94954c449c7a7d88269d2bdd118041e71e5aace7`)

На проверенном recursive Git tree inventory: **915 tracked files; 0 Python source/package artifacts** по следующим признакам:
- `.py`, `.pyc`, `.pyo`, `.whl`;
- `pyproject.toml`, `setup.py`, `setup.cfg`, `requirements*.txt`, `Pipfile`, `poetry.lock`, `uv.lock`.

В отдельном удаляющем коммите удалено 289 файлов: 280 Python-файлов, 7 wheel-архивов, `pyproject.toml` и старый ZIP-архив сборки. Старое приложение, старые Python tests и Python tools удалены, а не переносятся в новый Workbench.

## CI после удаления

- Удалён legacy workflow `.github/workflows/avic-core-ci.yml`, который запускал Python test matrix и Python acceptance harness.
- Из Modbus, KNX, SNMP и BACnet/IP workflow удалены Python setup и Python smoke/acceptance steps.
- Сохранены нативные C build/CTest gates и Rust Cargo gates.
- В Modbus workflow Cargo metadata читается через `jq`, а не через Python.
- HTML5 Engineering Tree CI и Rust-only Release Guard оставлены.
- На HEAD `f2dedfe89145d776b96d7c4efc85c94eddc9928c` GitHub Actions создал Rust Supervisor, KNX C Worker, Architecture Gate, Modbus C Workers, HTML5 Engineering Tree, Worker Data Plane, Rust-only Release Guard и BACnet/IP C Worker runs. При проверке они были pending/queued; **успешное прохождение не подтверждено**.

## Сохранённые новые компоненты

- `web/engineering-tree/`: самостоятельный HTML5/CSS/JavaScript Workbench с деревом, RU/EN и изменяемыми панелями.
- `rust/avic-engineering-api/`: read-only Engineering API с проверкой trusted EngineeringPrincipal и project/station grants.
- `rust/avic-engineering-core/`: canonical engineering model и transactional store.
- `rust/avic-engineering-host/src/lib.rs`: библиотечная композиция Host, API и раздача HTML/CSS/JS assets.
- `rust/avic-system-runtime/`: Rust Supervisor/Runtime lifecycle и IPC infrastructure.
- `native-workers/`: C protocol workers и нативные тесты.

## Блокирующие задачи до запуска нового AVIC

1. **Исполняемый Rust Host.** В дереве Host есть `src/lib.rs`, но нет `src/main.rs`; crate пока не является самостоятельным исполняемым приложением. Нужны конфигурация, безопасный bootstrap, listener, graceful shutdown и проверка восстановления Store.
2. **Безопасность и вход Workbench.** Реализовать production identity/session provider, persistent users, RBAC, CSRF, MFA/recovery/break-glass и подключить UI login. Не принимать identity/grants из недоверенных клиентских заголовков.
3. **Изменяющий Engineering API.** Текущий API в основном read-only. Нужны проверенные операции создания/изменения Project, Station, Network, Driver, Device, Point и их транзакционная запись.
4. **Полноценный Workbench.** Продолжить новый HTML5 интерфейс: дерево и контекстные действия, вкладки, свойства, Driver Manager, FBD/Wiresheet, Graphics, Alarms, History, Schedules. Не выдавать несуществующие функции за реализованные.
5. **Нативное acceptance покрытие.** Python tests/tools удалены по решению о полном отказе от Python. Их сценарии должны быть заменены тестами Rust/C и браузерными тестами по мере реализации соответствующих функций; текущее покрытие не эквивалентно удалённому набору.
6. **Windows/Linux acceptance без Python.** Проверить чистую сборку, запуск Host, API, C Workers, Supervisor, graceful stop/restart, IPC и HTML5 UI на обеих ОС.
7. **Release gate.** Подключить `scripts/check_rust_only_release.sh <staging-directory>` к реальному release workflow и проверить сформированный staging directory.

## Запрет на ложную готовность

Удаление Python-файлов подтверждено tree inventory. Это **не означает**, что новый AVIC уже полностью реализован или готов к эксплуатации. Пока не подтверждены исполняемый Host, production authentication, изменяющие API, полные инженерные workflows и Windows/Linux acceptance, продукт остаётся в стадии разработки.