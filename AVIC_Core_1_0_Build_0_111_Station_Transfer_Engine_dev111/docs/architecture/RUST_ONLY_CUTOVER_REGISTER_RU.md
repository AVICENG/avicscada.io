# Реестр полного удаления Python из AVIC

**Нормативное решение:** конечный AVIC продукт, установщик, Engineering Workbench, Engineering Host, Station Runtime, Supervisor и производственные инструменты не должны требовать Python, запускать Python или поставлять Python-код.

HTML5/CSS/JavaScript отвечает только за клиентский Workbench. Серверная инженерная модель, API, безопасность, хранение, компиляция, Runtime, команды, аварии, история, расписания и Deployment реализуются на Rust. Протокольные I/O Workers реализуются на C и управляются Rust Supervisor.

## Зафиксированная исходная точка

Проверенная ветка: `feat/canonical-point-bindings-fbd-graphics-v1`  
Проверенный HEAD: `94954c449c7a7d88269d2bdd118041e71e5aace7`

Фактически обнаружено:

| Область | Файл/компонент | Состояние на проверенном HEAD |
|---|---|---|
| Python packaging | `AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/pyproject.toml` | Активный setuptools package, `requires-python >=3.11`, Python dependencies и extras |
| Python Workbench HTTP | `avic_core/ui/app.py` | FastAPI application factory; импортирует Python application/domain/services |
| Python Workbench launcher | `avic_core/ui/__main__.py` | Запускает Uvicorn и `create_ui_app` |
| Rust workspace | `rust/Cargo.toml` | Уже содержит Engineering Core/API/Host, System Runtime и Security Core |
| Rust Engineering Host | `rust/avic-engineering-host/src/lib.rs` | Есть библиотечный Host composition; `src/main.rs` на проверенном пути отсутствует |
| CI tooling | `.github/workflows/architecture-gate.yml` | Внутри workflow есть inline `python` heredoc для проверки архитектурных условий |

Полный recursive Git tree inventory проверенного HEAD выполнен: **1 349 файлов проекта**, из них **384 Python-related файлов/артефактов**:
- 129 файлов в исходном `avic_core/`;
- 139 Python-файлов тестов в `tests/`;
- 12 Python-инструментов в `tools/`;
- 103 Python-файла в дублирующем build output `build/lib/avic_core/`;
- 1 корневой `pyproject.toml`.

Подсчёт включает Python source/bytecode и Python packaging metadata. Каталог `build/lib` — уже собранная копия Python package, а не самостоятельная Rust-реализация. Дополнительно workflow `.github/workflows/architecture-gate.yml` содержит inline Python validator. Следовательно, удаление одной UI-папки или одного launcher не решает задачу.

Этот inventory относится к точному исходному HEAD выше. Перед фактическим удалением нужно повторить recursive tree scan на актуальном cutover HEAD, потому что состав ветки может измениться. Не считать Python удалённым, пока любой Python runtime/package/build path остаётся в конечной сборке.

## Порядок удаления — с блокирующими критериями

1. **Rust executable host.** Создать реальный исполняемый Rust Host с конфигурацией, безопасным запуском, graceful shutdown, восстановлением Store и корректной ошибкой при отсутствии Security provider. Нельзя выдавать библиотечный crate за готовый исполняемый продукт.
2. **Rust Security.** Реализовать persistent users, one-time bootstrap, sessions, idle/absolute expiry, revocation, CSRF, MFA/TOTP, recovery, break-glass, SecretStore, audit integration и route-level RBAC. Сверить сценарии с текущими требованиями, но не переносить дефекты старой реализации.
3. **Rust Workbench API + HTML5 Workbench.** Реализовать все используемые UI маршруты и операции через Rust API. Новый UI строится с нуля по UX-ориентиру Niagara 5; Python UI не является исходником интерфейса.
4. **Station Runtime / Supervisor / drivers.** Подтвердить реальные lifecycle, data plane, command path, fencing, generation, recovery и Windows/Linux acceptance.
5. **Migration rehearsal.** Сохранить только те пользовательские данные и форматы, для которых определён и проверен миграционный путь. Старый Python runtime не запускать параллельно с новым Rust owner.
6. **Удаление Python.** Удалить Python package/source, Python packaging, зависимости, entry points, runtime launchers, Python tests/tools и Python-based CI scripts. Удалять по фактическому tree inventory, а не по предположению о структуре каталогов.
7. **Release gate.** Выполнять `scripts/check_rust_only_release.sh <staging-directory>` после формирования каждого релизного staging directory. Проверка должна быть обязательной в release workflow.

## Что уже сделано в этой ветке

- Добавлен shell-only release checker, который отклоняет Python source/bytecode, Python package metadata, wheel-файлы, `avic_core`, `site-packages` и Python environment metadata внутри release staging directory.

## Что ещё НЕ сделано

- Python source tree не удалён.
- `pyproject.toml` не удалён.
- FastAPI/Uvicorn Workbench launcher не удалён.
- Inline Python из Architecture Gate не переписан.
- Rust Host пока не подтверждён как самостоятельный исполняемый production binary.
- Release checker пока не подключён к release workflow и не запускался на реальном release staging directory.
- Полный tree inventory и exact-HEAD CI acceptance ещё требуются.

**Запрет на ложную готовность:** наличие Rust crates не означает, что Python уже заменён. Полное удаление фиксируется только после успешной Rust-only сборки, запуска и acceptance на Windows и Linux без установленного Python.
