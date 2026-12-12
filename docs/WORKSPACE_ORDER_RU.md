# Порядок рабочей области AVIC — 2026-12-12

## Назначение

Этот документ фиксирует единую рабочую линию, состояние параллельных PR и безопасный порядок интеграции. Он не заменяет `docs/MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md`: readiness и соответствие Niagara 5 учитываются только в master-матрице и только по проверенным доказательствам.

## 1. Базовая линия

**Текущая интеграционная база для продолжения разработки:** ветка `feat/rust-only-python-removal-v1`, PR #213, проверенный HEAD на момент аудита: `31afcee9d457b56439071465641dd09a3d37b93f`.

На этом SHA:
- 839 файлов в Git tree;
- 6 Cargo-манифестов: workspace, Engineering API, Engineering Core, Engineering Host, Security Core, System Runtime;
- 0 Python-артефактов по проверке расширений и типовых Python manifest-файлов;
- 10 уникальных workflow подтверждены: 11 запусков (Architecture Gate был запущен дважды), 28/28 jobs завершились успешно. Покрыты Rust Supervisor, Worker Data Plane SDK, BACnet/IP, BACnet MS/TP, Modbus TCP/RTU, KNX, SNMP, HTML5 Engineering Tree, Architecture Gate и Rust-only Release Guard.

Это **интеграционная ветка, а не утверждение, что код уже находится в main**. На момент аудита main имел 125 файлов, 0 Cargo-манифестов и 0 Python-артефактов. Не переносить всю интеграционную линию в main одним большим слиянием: сначала проверить историю и целевую цепочку PR. Master compliance matrix header синхронизирован с проверенным интеграционным срезом; readiness значения сохранены без повышения. После документального обновления матрицы на новом HEAD повторно запущен CI; окончательный статус берётся только из exact-HEAD runs.

## 2. Разделение рабочих направлений

### Основная линия — Rust/HTML5/C
- PR #213 — базовая Rust-only линия и общий CI. Оставить точкой сборки.
- Шесть существующих crates сохранять как единую архитектуру. Не создавать параллельный второй набор Core/Runtime/Supervisor crates.
- Rust владеет инженерной моделью, Station Runtime, FBD/compiler/scheduler, Point/Signal Runtime, командами, качеством, deployment и API.
- C остаётся протокольным worker-слоем под Rust Supervisor.
- HTML5/JavaScript — единственный новый Workbench UI. Python UI/runtime/tools не переносить.

### Acquisition / Station Runtime
- PR #235 — полезная отдельная реализация acquisition-модулей. На exact HEAD `e37496955a6e4254c6edc20174c3cbec556425ac` прошли 7/7 workflow и 21/21 jobs. Ветка сейчас на 21 commit ahead / 3 behind относительно HEAD основной линии; в ней есть `acquisition_runtime.rs`, но production Host pump и установка полного manifest set не подтверждены. Переносить после diff/rebase-проверки и полного CI, не сливать вслепую.
- PR #212 — содержит ценные Workbench и acquisition изменения (15 изменённых файлов), но ветка сильно разошлась с текущей базой (19 commits ahead / 430 behind); на exact HEAD `e2dac58c75e71429dd9bc8efe4563450eda54c99` workflow runs не обнаружены. Считать только источником выборочных изменений, не интеграционной базой.
- Открытый обязательный разрыв: VerifiedStationManifestSet должен собираться из всех проверенных driver manifests и устанавливаться в Station Runtime в Prepared до старта. Нельзя обходить эту проверку или устанавливать неполный набор после старта.
- Следом: Windows-проверка подписанного acquisition plan через защищённые file handles; затем сквозное чтение с simulator через Supervisor → Runtime.

### Discovery / Workbench / Network / Driver
- PR #219 остаётся открытым потомком ветки PR #218; сравнение показывает 25 commits ahead / 17 behind относительно HEAD PR #218. Сам PR #218 закрыт как устаревшая интеграционная линия; его branch и commits сохранены, но не использовать как новую базу.
- PR #231 — полезный пакет Network/Driver Managers, discovery и HTML5 Workbench. На его точном HEAD `4c61dfc859b9f19b0c2a2bd4de15daa7287d5b2d` связанные Architecture Gate, Native Core, Rust Supervisor и Worker Data Plane workflow прошли. Переносить его функциональные изменения выборочно в основную линию; не менять базу на всю старую цепочку автоматически.
- Сохранять единое дерево Project → Station → Network → Driver → Controller → Points. Discover не превращать в отдельную верхнеуровневую страницу.

### Security / HTTPS / Users
- PR #252–#257 — последовательная security-цепочка (policy/document, scoped permissions, roles, sessions, HTTPS host). PR #257 на точном HEAD `f90e4974d3be245433dbef55f6daeb0a0850ca90` прошёл четыре связанных workflow. Это не означает полного закрытия Security: Windows IdentityStore / SEC-12 остаётся отдельным обязательным gate.
- PR #258 — security compliance documentation; сверять с master Niagara matrix и фактическими реализациями, не считать сам документ доказательством готовности.

### Drivers
- PR #261 исправляет форматирование BACnet CMakeLists, но не подтверждает CMake configure/build или E2E; в истории есть как успешный, так и неуспешный Architecture Gate. Не повышать BACnet readiness.
- BACnet/IP и Modbus TCP развивать параллельно. Следующие gates: simulator E2E read, typed quality/status, затем Rust-authorized write + ACK + независимый readback. BACnet MS/TP остаётся отдельным worker и не должен теряться.

### Дополнительные открытые PR-цепочки — изолированы до переноса

На 2026-12-12 GitHub вернул первую страницу из 100 открытых PR. Это не один готовый релиз: значительная часть PR образует длинные stacked-цепочки, а некоторые начинаются от старых веток.

- **Workbench Watch:** #214 основан на Workbench-ветке #212; #216 и #217 продолжают Runtime Watch / Device Manager. Сохранить UI и API изменения, но не сливать цепочку целиком: #212 сильно разошёлся с текущей базой #213.
- **Discovery:** #219 содержит Host Owner BACnet/IP discovery, но основан на закрытой старой ветке #218. #226 продолжает persistence; #220/#221 — отдельная цепочка Discovery Inbox API/storage от Device Manager. #231 — Network/Driver Managers на базе #219. Переносить в #213 по вертикальным срезам, не менять корень проекта на старую ветку.
- **Station schema / Network config:** #233/#234 добавляют schema versioning; #236 → #237 → #238 строят typed NetworkConfig, API и host inventory. Это пока отдельная цепочка; поля UI остаются read-only, пока нет полного authorized Save/Apply/CAS/audit/readback.
- **Modbus write:** #215 основан на #213 и содержит simulator/write/readback workstream, но текущий HEAD должен пройти повторный Rust admission, C Worker, ACK и независимый readback gate. Наличие PR или старых тестов не разрешает включать запись.
- **Security / Users:** #241 → #242 → #244 → #246 → #247 → #248 → #249 → #250 → #251 → #252 → #253 → #254 → #255 → #256 → #257 — отдельная stacked-цепочка object permissions, persistent identity, role delegation, User Manager, sessions и HTTPS. Сохранять как security workstream; интегрировать после проверки совместимости с текущим Engineering Host. SEC-12 Windows IdentityStore остаётся незакрытым.
- **Прямые в main Draft:** #258 (security baseline docs) и #261 (BACnet CMake formatting) не являются готовыми к merge. #261 не доказывает CMake configure/build или driver E2E.

Правило для всех этих веток: не удалять их из Git и не закрывать автоматически только из-за возраста; перед закрытием проверить downstream PR и уникальные коммиты. Новую работу выполнять только в выбранной линии #213 либо в одном согласованном feature branch, а не создавать ещё один параллельный root.

## 3. Изоляция дублирующих и устаревших веток

- PR #124 закрыт как устаревшая giant driver-wave ветка: в её проверенном дереве было 298 Python-артефактов, 372 changed files и 732 commits. Ветка и история сохранены; выборочно полезные C Worker изменения могут быть перенесены после проверки. Потомки, включая #145, автоматически не закрывались.
- PR #262 закрыт как дублирующий трёх-crate foundation skeleton: основная линия уже содержит шесть crates. На exact HEAD `9626b30965d41336e592162677142ff19c59fdf6` Architecture Gate завершился failure в двух запусках, а Rust workspace jobs завершились failure на Linux и Windows. Ветка и 11 commits сохранены как архив; не интегрировать и не развивать второй foundation.
- PR #218 закрыт без удаления ветки и коммитов: его уникальные acquisition/discovery изменения и потомки PR #219/#231 остаются источниками для выборочного переноса. Старые DEV/driver ветки не удалять автоматически; не начинать в них новую разработку.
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
