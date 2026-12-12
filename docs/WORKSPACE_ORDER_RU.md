# Порядок рабочей области AVIC — 2026-12-12

## Назначение

Этот документ фиксирует единую рабочую линию, состояние параллельных PR и безопасный порядок интеграции. Он не заменяет `docs/MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md`: readiness и соответствие Niagara 5 учитываются только в master-матрице и только по проверенным доказательствам.

## 1. Базовая линия

**Текущая интеграционная база для продолжения разработки:** ветка `feat/rust-only-python-removal-v1`, PR #213, проверенный HEAD на момент аудита: `2dad224c09dfba1977bcef1191ebb96c1ee0504f`.

На этом SHA:
- 838 файлов в Git tree;
- 6 Cargo-манифестов: workspace, Engineering API, Engineering Core, Engineering Host, Security Core, System Runtime;
- 0 Python-артефактов по проверке расширений и типовых Python manifest-файлов;
- 10/10 связанных GitHub Actions workflow завершились успешно: Architecture Gate, Rust-only Release Guard, Rust Supervisor, Worker Data Plane SDK, BACnet/IP, BACnet MS/TP, Modbus TCP/RTU, KNX, SNMP, HTML5 Engineering Tree.

Это **интеграционная ветка, а не утверждение, что код уже находится в main**. На момент аудита main имел 125 файлов, 0 Cargo-манифестов и 0 Python-артефактов. Не переносить всю интеграционную линию в main одним большим слиянием: сначала проверить историю и целевую цепочку PR.

## 2. Разделение рабочих направлений

### Основная линия — Rust/HTML5/C
- PR #213 — базовая Rust-only линия и общий CI. Оставить точкой сборки.
- Шесть существующих crates сохранять как единую архитектуру. Не создавать параллельный второй набор Core/Runtime/Supervisor crates.
- Rust владеет инженерной моделью, Station Runtime, FBD/compiler/scheduler, Point/Signal Runtime, командами, качеством, deployment и API.
- C остаётся протокольным worker-слоем под Rust Supervisor.
- HTML5/JavaScript — единственный новый Workbench UI. Python UI/runtime/tools не переносить.

### Acquisition / Station Runtime
- PR #235 — полезная отдельная реализация acquisition-модулей. На его HEAD `e37496955a6e4254c6edc20174c3cbec556425ac` связанные workflow прошли. Ветка имеет небольшое расхождение с текущим HEAD базовой линии; переносить изменения после diff/rebase-проверки, не сливать целиком вслепую.
- PR #212 — содержит ценные Workbench и acquisition изменения, но его ветка сильно разошлась с текущей базой (19 commits ahead / 427 behind по сравнению веток на момент аудита), и на точном HEAD `e2dac58c75e71429dd9bc8efe4563450eda54c99` workflow runs не обнаружены. Считать источником выборочных изменений, не интеграционной базой.
- Открытый обязательный разрыв: VerifiedStationManifestSet должен собираться из всех проверенных driver manifests и устанавливаться в Station Runtime в Prepared до старта. Нельзя обходить эту проверку или устанавливать неполный набор после старта.
- Следом: Windows-проверка подписанного acquisition plan через защищённые file handles; затем сквозное чтение с simulator через Supervisor → Runtime.

### Discovery / Workbench / Network / Driver
- PR #219 и PR #218 образуют отдельную историческую цепочку; PR #219 имеет 25 commits ahead / 17 behind относительно PR #218 и требует отдельного аудита базы.
- PR #231 — полезный пакет Network/Driver Managers, discovery и HTML5 Workbench. На его точном HEAD `4c61dfc859b9f19b0c2a2bd4de15daa7287d5b2d` связанные Architecture Gate, Native Core, Rust Supervisor и Worker Data Plane workflow прошли. Переносить его функциональные изменения выборочно в основную линию; не менять базу на всю старую цепочку автоматически.
- Сохранять единое дерево Project → Station → Network → Driver → Controller → Points. Discover не превращать в отдельную верхнеуровневую страницу.

### Security / HTTPS / Users
- PR #252–#257 — последовательная security-цепочка (policy/document, scoped permissions, roles, sessions, HTTPS host). PR #257 на точном HEAD `f90e4974d3be245433dbef55f6daeb0a0850ca90` прошёл четыре связанных workflow. Это не означает полного закрытия Security: Windows IdentityStore / SEC-12 остаётся отдельным обязательным gate.
- PR #258 — security compliance documentation; сверять с master Niagara matrix и фактическими реализациями, не считать сам документ доказательством готовности.

### Drivers
- PR #261 исправляет форматирование BACnet CMakeLists, но не подтверждает CMake configure/build или E2E; в истории есть как успешный, так и неуспешный Architecture Gate. Не повышать BACnet readiness.
- BACnet/IP и Modbus TCP развивать параллельно. Следующие gates: simulator E2E read, typed quality/status, затем Rust-authorized write + ACK + независимый readback. BACnet MS/TP остаётся отдельным worker и не должен теряться.

## 3. Изоляция дублирующих и устаревших веток

- PR #262 — отдельный трёх-crate foundation skeleton, дублирующий уже существующую шестикрейтовую архитектуру. На его точном HEAD `9626b30965d41336e592162677142ff19c59fdf6` провалены Linux и Windows Format jobs; Architecture Gate провален из-за отсутствующих обязательных секций PR review. Не интегрировать и не расширять. Сохранить ветку как архив сравнения до проверки уникальных идей.
- PR #218 и старые DEV/driver ветки не удалять автоматически: сначала доказать, что их уникальный код перенесён или не нужен. Но не начинать в них новую разработку.
- Не создавать новые конкурирующие Foundation, Runtime, Workbench или Security PR, пока соответствующий пакет не интегрирован в выбранную линию.

## 4. Обязательные правила интеграции

1. Перед изменением зафиксировать base SHA, head SHA и список файлов.
2. Сравнить diff с шестью существующими crates и текущими ADR; выделить уникальные изменения и конфликты.
3. Переносить логические модули, а не целые устаревшие ветки или большие файлы поверх новых версий.
4. После переноса выполнить Linux и Windows fmt/test/clippy/build и профильные C Worker gates на точном HEAD.
5. E2E считать отдельным доказательством: успешный compile/CI сам по себе не подтверждает реальный BACnet/Modbus обмен.
6. Обновлять readiness только после проверенного кода, интеграции, тестов и эксплуатационной документации.
7. Python не добавлять. Найденные остатки сначала классифицировать; необходимые проверки перенести в Rust/C, затем удалить остатки в том же рабочем цикле без поломки CI.

## 5. Следующий порядок работ

1. Выравнивание acquisition: сравнить PR #235 с основной линией и перенести проверенные модули без дублирования.
2. Завершить установку полного VerifiedStationManifestSet до старта Station Runtime и Windows signed acquisition-plan resolver.
3. Интегрировать Discovery и Network/Driver Manager из PR #231 выборочно.
4. Довести HTML5 Workbench shell, дерево, inspector и context actions до работающих связей с Rust API.
5. Довести BACnet/IP и Modbus TCP simulator read/write/readback через Rust command admission; затем отдельные MS/TP и RTU gates.
6. Закрыть security sessions, RBAC, HTTPS, Windows IdentityStore, licensing/users.
7. Продолжить FBD, graphics/mnemoschemes, alarms/events, history/trends, schedules, deployment, backup и PC/JACE parity.

**Запрет на ложную готовность:** проценты master-матрицы не меняются от наличия PR, плана, skeleton, документа или одного зелёного workflow. Все readiness значения остаются привязанными к конкретным SHA и E2E доказательствам.
