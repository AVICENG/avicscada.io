# AVIC Project State — главный паспорт проекта

> **ОБЯЗАТЕЛЬНЫЙ ПРОТОКОЛ:** перед продолжением любой задачи сначала прочитать [AVIC_SESSION_CONTROL_RU.md](./AVIC_SESSION_CONTROL_RU.md). Он задаёт единый порядок проверки Git, веток, Niagara XML, dependency graph, Rust/HTML5 связей, PR и CI. Не просить повторно присылать ранее предоставленные материалы до проверки Git/Library/истории. Не создавать параллельные реестры. 


**Назначение:** обязательная стартовая точка для любого продолжения AVIC в новом разговоре.  
**Последнее обновление:** 2026-12-14  
**Репозиторий:** https://github.com/AVICENG/avicscada.io  
**Последний зафиксированный HEAD main в журнале работ перед этим обновлением:** `18b4d57ac522dafa8ab00564ba843f35b49d33c4`; последующий commit журнала: `375aea8e33b76ea3d90200099e20ce5a8a0df0e6`. При старте следующего сеанса HEAD обязательно получить заново.

> Этот паспорт — навигация по проекту, а не замена коду, тестам и профильным документам. Если сведения расходятся, приоритет: текущий код и CI на точном SHA → реестры/контракты в main → журнал решений → память разговора.

## Обязательная защита от путаницы (2026-12-14)

Перед каждым продолжением следовать [единому протоколу](./AVIC_SESSION_CONTROL_RU.md). Исторические SHA ниже по документу не являются текущими HEAD. Не делать выводов о состоянии ветки или PR по старому снимку. Проверять актуальный GitHub ref, PR и CI; сохранять checkpoint в work log. Уже перенесённые XML и схемы не переносить повторно — сначала сверять Git tree/commit history.

## 1. Главная цель продукта

Создать промышленную SCADA/engineering platform AVIC с полноценным инженерным Workbench и отдельным пользовательским web-интерфейсом опубликованных страниц.

**Целевая линия исполнения:** C protocol workers → Rust Core / Station Runtime → HTML5 / JavaScript Workbench и End-user Presentation.

- C — изолированный протокольный I/O. Worker не владеет инженерной моделью, деревом, WAL или историей.
- Rust — единственный владелец canonical engineering model, Station Runtime, FBD compiler/scheduler, Point/Signal Runtime, validation, commands, quality, alarms, history, schedules, artifacts, deployment coordination, pages/bindings, access control и AI gateway.
- HTML5/JavaScript — Workbench, дерево, редакторы, мнемосхемы, публикация и интерфейс конечного пользователя.
- Python полностью исключён из продукта: UI, runtime, tests, scripts, dependencies и CI. Не мигрировать старую Python UI/tree; удалять остатки при проверке соответствующих областей.

## 2. Главный пользовательский результат

Не ограничиваться инженерной оболочкой. AVIC должен позволять инженеру создать мнемосхему, привязать реальные точки, проверить и опубликовать её; конечный пользователь открывает её в обычном браузере после входа в систему.

Поток:
`Engineering Workbench → Page Definition → Rust validation/compiler → versioned Page Bundle → Deployment → Station Presentation Runtime → Browser`.

Workbench и End-user Presentation — разные контексты и сессии. Оператор получает только разрешённые страницы, данные и команды. Одинаковый station/page artifact contract должен работать на PC и JACE-class controller; полноценный Workbench на контроллере не обязателен.

## 3. Канонические документы

| Документ | Для чего читать |
|---|---|
| [INDEX_RU.md](./niagara-workbench/INDEX_RU.md) | Навигация по Niagara reference и подветкам |
| [AVIC_ARCHITECTURE_MODULE_MAP_RU.md](./niagara-workbench/AVIC_ARCHITECTURE_MODULE_MAP_RU.md) | Сквозная архитектура, слои, модули, конечные страницы |
| [NIAGARA_REFERENCE_RU.md](./niagara-workbench/NIAGARA_REFERENCE_RU.md) | Разбор предоставленных Niagara module descriptors |
| [NIAGARA_MODULE_DEPENDENCY_REGISTRY_RU.md](./niagara-workbench/NIAGARA_MODULE_DEPENDENCY_REGISTRY_RU.md) | Инвентаризация модулей и доказательных связей |
| [MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md](../MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md) | Общая функциональная матрица Niagara 5 → AVIC |
| [BRANCH_GOVERNANCE_RU.md](./niagara-workbench/BRANCH_GOVERNANCE_RU.md) | Правила безопасной работы и интеграции веток |
| [AVIC_DECISIONS_RU.md](./AVIC_DECISIONS_RU.md) | Принятые архитектурные решения и запреты |
| [AVIC_WORK_LOG_RU.md](./AVIC_WORK_LOG_RU.md) | Хронология выполненных изменений и проверок |

## 4. Архитектурные направления

| Область | Владелец/рабочая ветка |
|---|---|
| Общая HTML5 Workbench shell, Navigator, меню, workspace, inspector | `work/niagara-workbench-html5` |
| BACnet, Modbus, SNMP, CCN, discovery, network tree | `work/niagara-drivers-network` |
| Points, signals, FBD/Wire Sheet, blocks, compiler/scheduler | `work/niagara-fbd-control` |
| Graphics, mnemoschemes, SVG/HVAC library, page authoring/bindings | `work/niagara-graphics-mnemoschemes` |
| History, trends, alarms/events, schedules | `work/niagara-history-alarms-schedules` |
| Published web, users, roles, permissions, login/session, licensing integration | `work/niagara-web-security-users` |
| Интеграционная основа и контракты | `main` |

Назначение ветки не означает, что её текущий код принят в main. Не сливать старые разошедшиеся ветки целиком и не делать force-push. Сначала проверить HEAD, merge-base, diff и тесты; переносить тематическими PR.

## 5. Снимок веток на 2026-12-13

SHA получены из GitHub после документальных коммитов. Это только указатели HEAD, не подтверждение CI или готовности содержимого.

| Branch | HEAD SHA |
|---|---|
| `main` | `408db3b4a7aa1a0cf71ec5fe2a56b4d82aff63b0` |
| `work/niagara-workbench-html5` | `3f29181a4cf77deeb44de4f3034fbcb6e9afe509` |
| `work/niagara-drivers-network` | `fb6e8ba3e1f30e19410da494153ca7dd8a4e8cb7` |
| `work/niagara-fbd-control` | `e69f63b6cd28aac9ab06b323105563280c4f4265` |
| `work/niagara-graphics-mnemoschemes` | `f4836b829cd3eab2d2ad2bdaeb9c2cd7a1145601` |
| `work/niagara-history-alarms-schedules` | `ae80c1f61a7112044f4c46230af3d86a1f7e4202` |
| `work/niagara-web-security-users` | `81f99200479bc917b47a6f5293ec04710a487603` |

## 6. Что подтверждено на момент создания паспорта

- В `main` существуют Niagara reference, архитектурная карта, индекс, правила ветвления и общая матрица соответствия.
- В reference документированы 48 уникальных Niagara module headings (с повтором search profile в источнике) и 50 функциональных карточек Workbench.
- Архитектурная карта описывает Engineering Workbench и End-user Presentation отдельно.
- Общая матрица содержит 15 продуктовых областей и исходный аудит от 2026-12-08.
- Проверенный HEAD `main` сейчас: `9adecaedb17cbb56f4a2dd8d9b06d3a2840d8764`. Матрица указывает старый baseline `8eb57f4cdfb8e0074e5a1bb6cbdd23f435eeab01`; её readiness и CI-сведения необходимо перепроверить на актуальном HEAD прежде чем считать текущим статусом.
- Последние известные UI-изменения в ветке Workbench включали presentation workspace, Rust-hosted script route, кнопку «Страницы» и RU/EN View menu entry. CI на последнем известном срезе не был подтверждён как полностью PASS. Перед продолжением обязательно проверить фактический HEAD и workflow.
- В Library обнаружены исходные XML и восстановлены из них 5 raw descriptors в `docs/niagara-workbench/source-descriptors/`: `bacnet-rt`, `bacnet-ux`, `bacnet-wb`, `baja`, `bajaui-wb`. Ещё 13 полных dependency lists восстановлены из предыдущих пользовательских XML-сообщений и отмечены как `conversation_recovered`; 8 списков остаются частичными. Машиночитаемый граф: 26 descriptor records, 383 directed edges, 98 nodes. Architecture Gate run `49146839435` (run #4231) завершился PASS на commit `878af114ff682f7f5ffd66140d6dd64756c67078`; последующий run `49146856384` также PASS на commit `7112e4d592c4a069d815dad9f5e9fe449b89bc1f`. Это начальное покрытие, не полный Niagara graph.

## 7. Текущие открытые задачи — приоритет

1. **Стабилизировать главный HTML5 Workbench.** Проверить текущую ветку/HEAD, открыть UI, проверить shell/menu/tree/workspace/inspector и устранить все JS errors модульно. Нужен видимый результат, а не только каталог карточек.
2. **Закончить пользовательские страницы.** Page editor → typed bindings → Rust validation/publish → authenticated end-user pages; отделить демо UI от production readiness.
3. **Расширить подтверждённый dependency graph Niagara.** Сохранить raw XML для оставшихся профилей, заменить conversation-recovered списки на точные raw descriptors и довести частичные рёбра до полной проверки; UNKNOWN не заполнять догадкой.
4. **Сверить шесть профильных веток.** Проверить текущие SHA и divergence, не сливать их автоматически; определить нужные тематические изменения и синхронизацию.
5. **Обновить общую матрицу Niagara 5 → AVIC.** Пересчитать readiness только по проверенному коду/тестам на актуальных SHA; охватить тело, инструменты/«руки», пользовательский интерфейс/«голову», включая users и licensing.
6. **Расширить и закрепить registry gate.** Validator уже подключён к `architecture-gate.yml` на push в main и PR; требуется настроить branch protection required status check и расширить coverage до всех предоставленных raw descriptors.

## 8. Обязательная процедура начала каждого сеанса

1. Прочитать этот паспорт и журнал работ.
2. Получить актуальный HEAD `main` и нужной профильной ветки из GitHub.
3. Прочитать архитектурную карту и реестр зависимостей для затрагиваемого модуля.
4. Проверить соответствующую строку матрицы и последние CI runs exact HEAD.
5. Проверить незавершённые задачи и решения; не просить пользователя повторять уже записанное.
6. Только после сверки приступать к изменению кода.

## 9. Обязательная процедура завершения каждой задачи

- Записать branch + before/after SHA, файлы, цель изменения.
- Записать тесты и CI с точными run/commit и результатами PASS/FAIL/NOT RUN.
- Обновить dependency registry, матрицу и work log.
- Отметить блокеры и следующий конкретный шаг.
- Не называть макет реализацией; не называть наличие теста успешным тестом; не называть отдельный зелёный job успешным CI всего PR.

## 10. Отчётность и доказательства

Каждый отчёт показывает:
- **Тело:** drivers, runtime, points, FBD, history, alarms, schedules, deployment.
- **Руки:** Workbench shell, tree, editors, graphics tools, diagnostics, configuration.
- **Голова / конечный пользователь:** published pages, user login, RBAC, licensing, operator workflows.
- Dependencies, owner branch, exact files/commits, CI evidence, readiness.

Процент готовности допускается только при наличии проверенного кода и выполненных тестов на заявленном HEAD. План, XML, архитектурная схема, меню и demo screen не дают readiness credit.

## Обновление 2026-12-13 — Niagara descriptor catalog

Для пяти сохранённых исходных XML теперь создан структурированный каталог `docs/niagara-workbench/niagara-module-descriptor-catalog.json`: 867 типов, 131 agent mapping, 15 permission profiles, 147 Java permission entries; `bacnet-rt` объявляет `bacnet-wb` и `bacnet-ux` как moduleParts, а `baja` — NRE installation requirement `nre-core-*`. `baja` содержит неэкранированный `<<ALL FILES>>` в атрибуте FilePermission; исходник не исправлялся, исключение явно описано и проверяется CI. Validator теперь сверяет SHA-1 Git blob, полный список type names/classes/agent mappings, permission profile counts, moduleParts и NRE requirements с raw XML. CI Architecture Gate run `49147515657` на commit `0e6902fff27fa9237f7139403459d82cf9191555` — PASS. Это reference inventory; показатели готовности AVIC не повышались.
## Обновление 2026-12-13 — реальный Niagara Station/PX reference

В Library найден и локально проанализирован архив `tridium.zip` (не публикуется из-за реальных сетевых адресов, учётных данных и эксплуатационных данных). Извлечена обезличенная структурная карта в `docs/niagara-workbench/NIAGARA_STATION_AND_PX_REFERENCE_RU.md`. Реальный station BOG подтверждает верхнее дерево `Station → Services / Drivers / Apps / Graphics / Schedule`; 4 сети `NiagaraNetwork`, `ModbusTcpNetwork`, `BacnetOwsNetwork`, `KnxNetwork`; 37 Modbus TCP devices, 11 BACnet devices, 1 KNX device; 1,341 основных point objects, 120 HistoryConfig, 430 AlarmSourceExt. Архив содержит 77 активных PX pages с 10,409 presentation XML elements и binding/widget patterns (`BoundLabel`, `ValueBinding`, `SetPointBinding`, `ActionBinding`, `PopupBinding`, `PxInclude`, `AlarmConsole`, `AnalogMeter`, SVG `Picture`). Workbench profiles сохраняют sidebar, console, split position, path bar и profile state. Данные используются для уточнения AVIC HTML5 tree/page contracts; raw station archive, point identifiers, credentials and network endpoints не публикуются.

Architecture Gate run `49148025005` на commit `73a4664ca0d045f148f852f4a4349fd8269b768c` — PASS. F/I/A readiness не повышалась: это reference analysis, не AVIC implementation evidence.


## Обновление 2026-12-13 — Workbench branch browser regression

В `work/niagara-workbench-html5` HEAD `3f29181a4cf77deeb44de4f3034fbcb6e9afe509` прошёл CI run `49151119446` (success): native Modbus TCP simulator build, JS syntax, Playwright browser race regression, module menu action contract test, Niagara Station tree node kind test, static asset checks и Rust API-only frontend boundary. Из исправлений: 51 module cards; все 23 menu catalog actions теперь имеют switch handlers; context-menu bilingual actions; explicit first-result handling and cleared-result count in SearchSideBar tests; end-user preview test selects AHU page before editor; added presentation.js test route; module descriptions aligned with source XML type/agent details. This is branch evidence only; branch not merged to main, so main readiness percentages are unchanged.

The UI branch now recognizes Services/Graphics/Schedule/History/Alarms/User/Role icon kinds. Backend `TreeNodeKind` and `station_tree_api.rs` still do not emit these Niagara branches. The real station reference and documented target tree must not be confused with implemented API nodes. Published-page preview remains demo/sample; Publish stays disabled until Rust page publish/deployment APIs are connected. The browser test's Modbus TCP simulator value path explicitly does not prove C Worker → Rust Runtime admission or production driver integration.

## Дополнительная проверка 2026-12-13 — существующий Rust Page Model

Проверен `avic-engineering-core/src/web_application.rs`: уже существуют типизированные `WebApplicationDocument` (Site/Folder/Page), `PageDocument`, `PageElementKind` (Heading/Text/Card/Image/PointValue/Graphic/Divider/Link), stable point/graphic/asset references, validation и immutable publication payload builder. Но модуль прямо оставляет transactional persistence, server-side RBAC, HTTP routing/authentication и Published Runtime внешним Host-интеграциям. `station_tree_api.rs` не принимает `WebApplicationDocument`, поэтому Graphics → Pages пока не отображается в canonical Navigator. `station_model.rs` содержит Networks/Drivers/Devices/Points, но не Services/History/Alarms/Schedules. Следующий backend этап — связать Page Model с persisted Rust store/API и Station Tree; затем добавить типизированные сервисные модели. Не считать текущий HTML5 demo preview опубликованными страницами.
