# Карта продуктовой линии AVIC и консолидация веток

**Срез:** 2026-12-20  
**Карта добавлена в PR #270 коммитом:** `5349125b16f13be7b0fcb16beb1947144162806b` (следующий commit фиксирует статус закрытия #266).
**Репозиторий:** `AVICENG/avicscada.io`  
**Назначение:** единая карта того, что является продуктовой линией, что остаётся источником для выборочного переноса, а что нельзя считать интегрированным.

## 1. Главный вывод

В репозитории обнаружено **286 уникальных веток** в полной пагинации поиска GitHub. Полный перечень по группам и связь с head открытых PR вынесены в [инвентаризацию веток](BRANCH_INVENTORY_2026-12-20_RU.md). В открытых PR присутствуют несколько независимых и глубоко разошедшихся стеков. Название ветки или статус `mergeable=true` не означает, что её можно безопасно влить в продукт.

**Единая текущая линия интеграции:** PR #270, ветка `fix/niagara-web-pages-station-tree-validation-v2`, HEAD `56863373a2ddd693ac8db339f91adc9cee02d12a`, база `work/niagara-workbench-html5`. Эта ветка остаётся единственным местом продуктовой интеграции; source PR не являются самостоятельными продуктами.

Это не означает, что `main` уже содержит продукт. Сравнение показало:
- #270 branch vs `work/niagara-workbench-html5`: ahead 480, behind 0 (до последнего консолидационного commit; текущая точка на несколько commits впереди).
- #270 branch vs `main`: diverged, ahead 6028, behind 395; merge base `daf78e63bd0874337f5cb9535bdaca9eb3842ebb` (срез compare до последнего консолидационного commit).
- `work/niagara-workbench-html5` vs `main`: diverged, ahead 5546, behind 395.

Следовательно, нельзя менять base #270 на `main`, массово вливать #270 в `main` или удалять его базовую ветку без отдельного плана reconciliation. Сначала фиксируется единый интеграционный граф, затем выполняется контролируемое сближение с `main`.

## 2. Каноническая продуктовая архитектура

- **HTML5 Workbench** — UI, меню, дерево, managers, editors, pages, FBD, operator views.
- **Rust Engineering Core** — каноническая модель Project/Station/Network/Driver/Device/Point, команды, validation, authorization, audit, import/export и publication.
- **Rust Station Runtime** — acquisition, Point/Signal Runtime, FBD scheduler, alarms/history/schedules, durable state.
- **Rust Supervisor / Host** — lifecycle, worker admission, IPC, fencing, leases, recovery, deployment coordination.
- **BACnet** — изолированный C protocol Worker; Rust владеет orchestration, manager semantics, canonical Station state и durable storage.
- **Все прочие драйверы** — целевая архитектура Rust Worker only; старые C-ветки для KNX/Modbus/MQTT не считать нормативной реализацией.
- **Python** — полностью исключён из продукта, UI, runtime, тестов, harness, config и CI. BACnet C не удалять.

## 3. Основные интеграционные линии

### A. Workbench / Engineering Tree — основная продуктовая линия

| Элемент | Состояние | Решение |
|---|---|---|
| #270 `fix/niagara-web-pages-station-tree-validation-v2` | 467 commits над `work/niagara-workbench-html5`; exact-head CI частично завершён | **KEEP — основной интеграционный PR** |
| `work/niagara-workbench-html5` | базовая ветка #270; сама глубоко diverged от main | **KEEP — не удалять до переноса и reconciliation** |
| #263 `feat/workbench-shell-rust-only-base` | Rust-hosted shell; parent chain старой rust-only ветки | **HOLD — источник полезных UI/host изменений, не отдельный продукт** |
| #264 `workbench/niagara5-square-shell` | одно-коммитный shell preview на main; квадратный UI, контекстные действия, RU/EN, splitters; runtime не подключён | **HOLD — использовать как визуальный reference; не считать runtime** |
| #266 `feat/workbench-tridium-classic-chrome` | голубовато-серый chrome | **CLOSED — конфликтует с утверждённым белым/графитовым визуальным направлением; ветка сохранена как исторический источник** |

Не создавать параллельную Workbench оболочку. Визуальные решения из #264 можно переносить в основную линию только после проверки фактического UI и сравнения с Niagara.

### B. BACnet — несколько стеков, требуется сведение

**Семантический эталон для переноса:** [BACnet consolidation crosswalk — Niagara ZIP → AVIC](niagara-parity/BACNET_CONSOLIDATION_CROSSWALK_RU.md). В #270 перенесены четыре ZIP-derived manager/protocol behavior documents; Device Manager и Point Manager column contracts выровнены с Niagara и имеют regression tests. Это не означает готовность BACnet Worker/API вертикали.

| PR | Ветка / база | Состояние | Решение |
|---|---|---|---|
| #271 | `work/bacnet-manager-contracts` → `work/niagara-drivers-network` | manager contracts, ReadRange; 1208 commits | **KEEP AS BACNET SOURCE BASE; не вливать целиком в #270** |
| #277 | `work/bacnet-niagara-mixed-name-gate-current` → #271 | mixed-page Learn strategy; 14 commits | **KEEP; переносить вместе с manager semantics после diff review** |
| #278 | `work/bacnet-server-niagara-export-model` → #277 | Server/COV; 761 commits | **KEEP ISOLATED; selective port only** |
| #282 | `work/bacnet-schedule-calendar-import-current` → #271 | Schedule CharacterString, Windows stack fix; 22 commits | **KEEP; C Worker Linux/Windows codec checks заявлены PASS на HEAD 9515bd2...** |
| #283 | `work/bacnet-calendar-learn-current` → #282 | Calendar import, CalendarReference, atomic Schedule/Calendar transaction; 58 commits | **KEEP; exact-head CI и simulator E2E pending** |
| #272 → #273 → #274 | Schedule validation → wire decode → Supervisor import | более ранний stacked path | **HOLD; сравнить с #282/#283, переносить только уникальные недостающие части** |
| #276 | `work/bacnet-niagara-schedule-reference-inference` → #271 | Schedule type inference и более широкий import implementation; mergeable=false | **HOLD; не закрывать до сравнения с #282/#283 — возможен уникальный inference код** |

Критически важно: сравнение #278 с #271 показывает diverged, ahead 775 / behind 9, merge base `9172237d...`. Это не обычный небольшой PR. Не делать wholesale merge и не retarget без анализа зависимостей.

Текущая цепочка BACnet должна быть сведена в одну последовательность:
1. manager contracts + Learn semantics;
2. C Worker codec/read commands;
3. Rust Supervisor adapter;
4. Rust Station import/transaction;
5. Workbench managers;
6. BACnet Server/COV отдельно от BACnet client;
7. независимый simulator/peer E2E, restart/replay и Linux/Windows acceptance.

### C. FBD / Graphics

| PR / ветка | Состояние | Решение |
|---|---|---|
| #267 `work/niagara5-derived-avic-v1` | начало Niagara-derived component library | **KEEP AS SOURCE; интегрировать в Rust FBD compiler/runtime, не отдельной веткой продукта** |
| `work/niagara-fbd-control`, `work/niagara-graphics-mnemoschemes` | старые тематические ветки | **HOLD; сверить с текущим Rust FBD и Pages** |

Нельзя считать FBD завершённым только по наличию compiler/runtime foundations. Нужны typed library, граф, references, artifact activation, runtime point inputs и command outputs.

### D. Security / Identity / HTTPS

Открытые PR #247–#257 образуют одну последовательность security work: role delegation → persistent identity/RBAC → object/category permissions → Security Manager UI → security document/policy → route guardrails → scoped role resolution → HTTP session authentication → HTTPS baseline → HTTPS host.

Решение:
- **Не держать эти PR как 10 независимых продуктовых направлений.**
- Свести их в один Security integration stack на Rust Host/Core.
- Сохранить каждый уникальный слой до подтверждения, что следующий слой действительно содержит его код.
- #258 — отдельный security compliance документ; переносить в единую матрицу, не создавать вторую шкалу готовности.
- Production acceptance блокируется отсутствием полной Host↔Station Runtime trust/session/provisioning composition.

### E. Station model / Runtime / Supervisor

Ранние PR #164, #166, #168, #171, #172, #175, #178, #182, #185, #186, #191, #198, #199, #202, #203, #205–#213, #235–#238 и related ветки представляют последовательные слои Station domain/store/tree, acquisition, runtime, HTTP host, RBAC и Workbench.

Решение:
- считать их **источниками кода/истории**, а не независимыми product trunks;
- не закрывать по одному только возрасту;
- переносить/сводить в текущую Rust product line после проверки, что реализация не потеряна и не дублируется;
- отдельный блокер — реальный authenticated Host↔Station Runtime control client и включённый production provisioning, а не только тестовые handshake primitives.

### F. Architecture / CI / Legacy driver branches

Ветки `architecture/*`, `runtime/*`, `drivers/*`, `ci/*` содержат много DEV350–DEV371 промежуточных итераций и драйверных прототипов. Имена с `final`, `accepted`, `current`, `rebased` не являются доказательством актуальности.

Решение:
- сохранить только последнюю доказанную реализацию каждого контракта в интеграционной линии;
- не переносить старые KNX/Modbus C implementation в нарушение Rust-only driver policy;
- старые BACnet C ветки проверять на уникальные protocol fixes, не удалять до сверки;
- Python cleanup ветки использовать только как исторический источник проверки; Python не возвращать.

## 4. CI на точном HEAD #270

HEAD: `d15a75c09946650b146069e019d3c61bb1963463`

| Workflow | Статус на момент среза |
|---|---|
| Rust-only Release Guard | PASS |
| Architecture Gate | PASS |
| HTML5 Engineering Tree CI | PASS |
| Worker Data Plane SDK CI | PASS |
| KNX C Worker CI | PASS |
| BACnet/IP C Worker CI | IN_PROGRESS |
| Rust Supervisor CI | IN_PROGRESS |
| Modbus TCP/RTU CI | IN_PROGRESS |

Пока не все exact-head workflow завершены, readiness не повышать и #270 не объявлять production accepted.

## 5. Правила консолидации и отключения веток

1. **Одна продуктовая интеграционная линия.** Все PR должны иметь явный статус: PRODUCT INTEGRATION / SOURCE STACK / HOLD / RETIRED.
2. **Одна тема — один стек.** Новые `current/final/rebased/v2` ветки не создавать без доказанной причины.
3. **Сначала compare + file overlap + dependency review, затем port.** `mergeable=true` не заменяет архитектурную проверку.
4. **Закрывать PR можно после фиксации уникального кода.** Закрытие PR не означает, что ветка удалена.
5. **Удалять remote branch можно только после проверки всех открытых PR, downstream bases, CI и уникальных commits.**
6. **Не удалять #270, его base, #271 manager source, #278 Server/COV, #282/#283 Schedule/Calendar и authenticated control client work до их выборочного переноса и повторной проверки.**
7. **Не сливать напрямую в main**, пока не подготовлен и не проверен reconciliation plan: #270 и его base имеют значительную divergence от main.
8. Каждый интегрированный блок получает exact commit, Linux/Windows CI и соответствующий vertical E2E evidence. Документы и design PR не увеличивают readiness.

## 6. Порядок сведения

1. Зафиксировать #270 как текущую интеграционную линию и завершить exact-head CI.
2. Сравнить #271/#277/#278 с #270; создать один BACnet port plan по файлам и зависимостям.
3. Свести Schedule chain: #272–#276 против #282/#283; не потерять type inference, wire decoder и Supervisor import.
4. Включить Server/COV из #278 только после устранения Windows durable-store replace failure и подтверждения независимым BACnet peer.
5. Свести Workbench shell/UI: #263/#264/#266; оставить одну визуальную систему, соответствующую белому/графитовому Niagara-style shell.
6. Свести Security и Station Runtime stack, закрыть production Host provisioning/control transport.
7. Только после этого подготовить контролируемый перенос интеграционной линии к `main`.

## 7. Что означает «лишнее отключено»

Ветка считается кандидатом на отключение, если:
- её PR закрыт или явно заменён более новым PR;
- downstream PR не ссылаются на неё как на base;
- все уникальные commits перенесены или признаны не нужными;
- exact-head проверки и diff подтверждают отсутствие потери;
- нет незавершённого CI/evidence, необходимого для принятия решения.

До выполнения этих условий ветка получает статус HOLD, а не удаляется по совпадению имени или возраста.


## Актуальное решение единой линии — 2026-12-20

**Каноническая integration line:** PR #270 / `fix/niagara-web-pages-station-tree-validation-v2`. Не создавать вторую product branch. Основа Workbench — `work/niagara-workbench-html5`, которая является потомком `feat/rust-only-python-removal-v1` (518 commits ahead, 0 behind по проверенному compare). `main` пока остаётся отдельной расходящейся историей; не делать массовый merge и не retarget PR #270 на main до отдельного reconciliation.

### Единый владелец функций

| Слой | Единственный владелец |
|---|---|
| BACnet wire protocol | Один C BACnet Worker под Rust Supervisor |
| BACnet manager semantics, discovery/Learn, commands, transactions, audit, history and schedules | Rust Engineering Core / Station Runtime |
| Worker lifecycle, lease/fencing, IPC, authenticated provisioning | Rust Supervisor / Host |
| Workbench tree, managers, editors and operator UI | Одна HTML5 Workbench |
| Modbus TCP/RTU и все не-BACnet drivers | Rust Workers only |
| Build/test/runtime/CI | Native Rust/C/JavaScript tooling; Python запрещён |

### Source PR disposition

- **#270 — PRODUCT INTEGRATION.** Единственная текущая интеграционная линия; не production accepted до полного exact-HEAD Linux/Windows и vertical E2E.
- **#271 — BACnet SOURCE STACK.** Извлекать уникальные RPM, segmented ComplexACK, metadata, ReadRange/Learn and schedule protocol capabilities. Не вливать 1208-commit историю целиком.
- **#277 — BACnet LEARN SOURCE.** Сохранить только уникальную mixed-name Learn strategy и simulator E2E; Niagara behavior docs уже перенесены в #270.
- **#278 — BACnet SERVER/COV SOURCE.** Отдельная server capability, не альтернативный BACnet client. Исправить Windows durable-store replace и доказать independent peer E2E перед портом.
- **#282/#283 — SCHEDULE/CALENDAR SOURCE STACK.** Переносить codec + typed model + CalendarReference + atomic Station transaction как одну capability; сравнить с #272–#276, исключить повторные реализации.
- **#263/#264 — WORKBENCH SOURCE/REFERENCE.** Переносить только уникальные UI/host изменения в единственную HTML5 оболочку; не создавать второй shell.
- **#257 и security PR chain — SECURITY SOURCE STACK.** Свести в существующий Rust Host/Security Core; production acceptance блокируется отсутствующей Host↔Station authenticated control/provisioning composition.
- **#267 — FBD SOURCE.** Интегрировать в единственный Rust FBD compiler/runtime, не создавать отдельный FBD product.

### Уже перенесено в #270 на текущем участке

- Niagara ZIP-derived BACnet manager/discovery/COV/history/schedule behavior documents and crosswalk.
- Device Manager / Point Manager column contracts and regression tests.
- RPM planner, Niagara object/property metadata catalog, segmented ComplexACK reassembly patch and tests copied selectively from #271. Это protocol foundation; до подключения RPM command path в Worker и Rust Learn flow нельзя заявлять полноценный RPM/Learn.

### Запрет на закрытие/удаление

Ни один source PR не закрывать и ни одну branch не удалять, пока все уникальные capabilities, downstream dependencies and exact-head test evidence не перенесены в #270. После этого PR переводится в retired/closed, ветка удаляется только если на неё нет downstream bases и исторические commits сохранены в Git.

Tracking: [Issue #284 — one canonical product line](https://github.com/AVICENG/avicscada.io/issues/284).
