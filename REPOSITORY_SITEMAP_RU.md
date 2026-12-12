# AVIC Repository Map

## Основные области

- `.github/workflows/` — CI для Rust, C Workers, HTML5 Workbench и архитектурных gates.
- `docs/architecture/` — нормативные ADR и архитектурные решения.
- `AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/rust/` — Rust workspace: Engineering Host, Engineering API, Engineering Core, Security Core, System Runtime и Supervisor.
- `AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/native-workers/` — C protocol Workers и Worker Data Plane SDK.
- `web/engineering-tree/` — новый HTML5 Engineering Workbench tree.
- `scripts/` — сборочные и release automation scripts.

## Целевая архитектура

Rust является единственным серверным и исполняемым инженерным контуром. C Workers обеспечивают протокольный I/O под управлением Rust Supervisor. HTML5/CSS/JavaScript реализует клиентский Workbench через Rust Engineering API.

## Правила изменений

- Новая инженерная логика и authoritative state размещаются в Rust.
- Протокольный I/O реализуется в C Workers.
- UI реализуется в HTML5/CSS/JavaScript.
- Каждая функция должна иметь native tests и проверенный путь запуска на Windows/Linux.
- Наличие файла или экрана не считается подтверждением полной готовности функции.
