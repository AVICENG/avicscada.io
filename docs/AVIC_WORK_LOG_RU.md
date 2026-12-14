# AVIC — журнал работ

## 2026-12-13 — Создан единый контур сохранения контекста

- **Цель:** сделать общую картину проекта восстанавливаемой в каждом новом разговоре.
- **Branch:** `main`.
- **HEAD до документальных изменений:** `9adecaedb17cbb56f4a2dd8d9b06d3a2840d8764`.
- **Документы созданы и проверены чтением из main:** `docs/AVIC_PROJECT_STATE_RU.md`, `docs/AVIC_DECISIONS_RU.md`, `docs/AVIC_WORK_LOG_RU.md`, `docs/niagara-workbench/NIAGARA_MODULE_DEPENDENCY_REGISTRY_RU.md`; индекс обновлён ссылками.
- **Коммиты создания:** project state `b25b2292400a07d9cc75eae6a4de99d6453d7d15`; decisions `0be4f606d8e6fd13c2e729628c51b8a3dfed7023`; work log `ab8989210a35d897ff6849bf595e106d65cab7d2`; dependency registry `9ad133116b2039488d87c1085482b9c24cca4a0f`; index `af2c25586b9dba2071ff267aa5eff792aa36ba09`.
- **Обновление паспорта со снимком SHA веток:** commit `53ccac33a517caf535b76561e5008102654ac9d2`.
- **Основание:** текущие документы main: `INDEX_RU.md`, `AVIC_ARCHITECTURE_MODULE_MAP_RU.md`, `NIAGARA_REFERENCE_RU.md`, `BRANCH_GOVERNANCE_RU.md`, `MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md`.
- **Важное расхождение:** матрица содержит audit date 2026-12-08 и baseline HEAD `8eb57f4cdfb8e0074e5a1bb6cbdd23f435eeab01`, тогда как актуальный main при проверке — `9adecaedb17cbb56f4a2dd8d9b06d3a2840d8764`. Старые readiness/CI сведения не выдавать за актуальные.
- **Проверки:** чтение существующих документов и получение main HEAD выполнены. Документальные изменения сами по себе не являются CI PASS.
- **Ограничения:** исходные raw XML не представлены в репозитории полным архивом; текущий реестр отмечает это и не утверждает, что все XML edges уже нормализованы. Последний известный UI CI status не был подтверждён как полностью зелёный.
- **Следующий шаг:** проверить созданные файлы и index links; затем сделать dependency graph extraction с evidence, обновить gate; отдельно аудит UI branch и визуальная проверка Workbench + end-user pages.
## 2026-12-13 — Niagara dependency graph and executable Architecture Gate

- **Library source recovery:** found the user's original XML text uploads in ChatGPT Library. Preserved exact module bodies in `docs/niagara-workbench/source-descriptors/`: `bacnet-rt`, `bacnet-ux`, `bacnet-wb`, `baja`, `bajaui-wb`.
- **Prior conversation recovery:** recovered full ordered dependency arrays for 13 additional profiles from earlier user-provided XML messages; they are labelled `conversation_recovered`, not raw archived XML. Eight further profiles carry only partial dependency summaries and remain `dependenciesComplete: false`.
- **Machine graph:** `docs/niagara-workbench/niagara-module-dependencies.json` — 26 descriptor records, 383 directed edges, 98 nodes.
- **Validator:** `scripts/architecture/validate-niagara-dependency-registry.mjs` checks descriptor identity/profile, raw XML dependency order and moduleParts, unique IDs/edges, node coverage, evidence provenance, and requires ADR + reason for edge/module removal.
- **Workflow:** `.github/workflows/architecture-gate.yml` now checks the registry on `push` to `main` and PRs; PR body requires a dedicated Niagara dependency review section/checklist.
- **CI evidence:** Architecture Gate run `49146839435` (run #4231), commit `878af114ff682f7f5ffd66140d6dd64756c67078` — PASS. Run `49146856384`, commit `7112e4d592c4a069d815dad9f5e9fe449b89bc1f` — PASS. First run initially failed because modulePart-only profiles were not added to graph nodes; fixed by including every descriptor as a node, then reran successfully.
- **Remaining limits:** graph is partial. Raw XML is archived for five descriptors only; recovered conversation arrays are not byte-for-byte XML archives; eight lists are partial; all remaining Niagara module profiles still need source recovery/normalization. Branch protection required-check configuration was not changed or verified.
- **Next:** recover raw descriptors for remaining profiles, especially Modbus Core/Slave/TCP, SNMP, BACnet OWS/AWS, Workbench/Graphics, History/Alarm/Schedule; expand JSON and keep the gate green.
- **Push-baseline regression check:** workflow now supplies `BASE_SHA` from the PR base commit or previous push commit. Architecture Gate run `49146993277` on commit `a895c9fa3e7a33dd9e20562cf7c81646caec32b1` — PASS with baseline comparison enabled; no unapproved dependency/module removals detected.

## 2026-12-13 — Niagara descriptor type/agent/permission catalog

- Recovered five raw XML descriptors from Library are now structurally catalogued in `docs/niagara-workbench/niagara-module-descriptor-catalog.json` and explained in `NIAGARA_DESCRIPTOR_CATALOG_RU.md`.
- Extracted from the five descriptors: 867 type definitions, 131 agent `on` mappings, 15 permission profiles, 147 Java permission entries; two BACnet `modulePart` relationships; one NRE installation requirement (`nre-core-*`, version `4.7.110.32`) in `baja`.
- Preserved source XML unchanged. `baja` includes unescaped `<<ALL FILES>>` in a FilePermission attribute; catalog explicitly marks recovery parsing and CI reports the exception instead of silently modifying source.
- Architecture validator now checks raw descriptor Git blob SHA, every type name/class/agent mapping, permission profile counts, moduleParts, and NRE installation requirements against the structured catalog.
- CI: Architecture Gate run `49147515657` on `0e6902fff27fa9237f7139403459d82cf9191555` — PASS. Earlier intermediate runs failed due to regex escaping; fixed and re-run. Do not treat those failed runs as accepted evidence.
- No AVIC readiness percentages changed: descriptor extraction is Niagara reference evidence, not AVIC implementation/test evidence.
- Remaining source gap: only five raw module descriptors are currently archived. Other modules such as `snmp-wb`, `snmpMigrator-wb`, `bacnetAlarmRouter-rt/doc`, Modbus, Workbench, Graphics, History, Alarm and Schedule must be upgraded from conversation/reference summaries to exact raw descriptors when their source text is available. The exact full `snmp-wb` arrays were not available in the recovered context, so no edges were invented.
- Updated the single Niagara 5 compliance matrix with a separate **source descriptor coverage** section. F/I/A readiness percentages were intentionally not changed because source XML is reference evidence, not AVIC implementation or acceptance evidence.
- Attempted to verify GitHub `main` branch protection through the available integration; GitHub returned 403 Resource not accessible by integration. Required-status branch protection therefore remains **NOT VERIFIED**, not assumed enabled.
## 2026-12-13 — Real Niagara station tree and PX reference

- Found archived `tridium.zip` in Library. Inspected it locally; it contains a station backup, Workbench navigation/profile state, 82 PX files (77 active, 5 in trash), shared images/SVGs and `config.bog` as a ZIP containing a 2.19 MB bajaObjectGraph XML. The archive is not copied to GitHub because it contains real network endpoints, credentials and operational station data.
- Added sanitized structural inventory `docs/niagara-workbench/NIAGARA_STATION_AND_PX_REFERENCE_RU.md` and linked it from the Niagara index and architecture module map.
- Verified real Station top-level branches: 22 Services, 4 Drivers networks, Apps, Graphics (11 folders), Schedule. Network types: NiagaraNetwork, ModbusTcpNetwork (37 devices), BacnetOwsNetwork (11 BACnet devices), KnxNetwork (1 device).
- Verified 1,341 objects across NumericPoint/BooleanPoint/NumericWritable/BooleanWritable; 120 HistoryConfig; 430 AlarmSourceExt; 69 PxView nodes.
- Parsed 77 active PX files: 10,409 presentation elements; 1,370 BoundLabelBinding, 324 ValueBinding, 65 SetPointBinding, 135 ActionBinding, 51 PopupBinding, 75 PxInclude, 243 ImageButton, 2 AlarmConsole, 8 AnalogMeter and SVG Picture references. This is concrete source evidence for Page Model / Widget Registry / Binding Resolver design, not AVIC implementation.
- Workbench saved profiles confirm persistent sidebar, console, horizontal split, path bar and profile state; operator page navigation is separate from Workbench navigation.
- Added this evidence to the single Niagara 5 compliance matrix as reference-only. No F/I/A readiness values were changed.
- Architecture Gate run `49148025005` on commit `73a4664ca0d045f148f852f4a4349fd8269b768c` — PASS.
- Next: use this source map to refine the HTML5 Workbench tree and Page Editor contracts, then inspect/verify the current Workbench branch and its browser tests. Do not upload the original site archive or publish point names, users, addresses or secrets.


## 2026-12-13 — HTML5 Workbench branch regression and module menu fixes

- Workbench branch HEAD `3f29181a4cf77deeb44de4f3034fbcb6e9afe509` passed CI run `49151119446`: native Modbus TCP simulator build, JavaScript syntax, Playwright browser race regression, menu action contract test, Niagara tree node kind test, static asset checks and Rust API-only frontend boundary.
- Fixed an unterminated Batch Jobs menu catalog array that broke JavaScript parsing; added handlers for all 23 module catalog actions and a regression test that blocks unhandled/dead menu routes.
- Expanded Navigator icon mapping for Niagara station service, graphics, schedule, history, alarm, user and role kinds; added a test covering these types. This is UI presentation support only; backend does not yet emit those branches.
- Corrected stale browser assertions and missing module descriptions for Niagara UI Framework, Baja foundation, Modbus Core/Async, Batch Jobs, BACnet Core/AWS/Utilities, SNMP, CCN, Serial and Search. Added a test route for `presentation.js`, fixed AHU editor selection and search-result selectors/count assertions.
- The browser smoke test builds the native Modbus TCP simulator and verifies the simulator→browser value path; it explicitly does **not** verify C Worker→Rust Runtime admission or production driver integration.
- End-user page preview is still marked demo/sample and Publish remains disabled until Rust page publish/deployment APIs are implemented.
- No code was merged to `main`; UI branch remains separate. No Niagara 5 compliance readiness percentages were increased on main.

- Follow-up Rust source inspection: `web_application.rs` already provides a typed Site/Folder/Page and PageElement contract plus validation/immutable publication payload creation, but persistence, RBAC, HTTP API and Published Runtime are not implemented in that module. `station_tree_api.rs` does not yet project this WebApplicationDocument; `station_model.rs` still has no Services/History/Alarms/Schedules model. This is the next concrete backend integration slice; keep the HTML5 preview labelled demo until the store/API/runtime chain is connected.


## 2026-12-14 — XML-driven Rust and HTML5 conformance audit
- Confirmed current `main` HEAD from GitHub: `c378ed37dd8ead93d42ca5300e58915bd5cfda5c`.
- Read the single Niagara 5 compliance matrix, architecture module map, Niagara module dependency registry, Niagara Station/PX reference, decisions and work log.
- The compliance matrix still carries an older audit date/baseline (`2026-12-08`, HEAD `8eb57f4cdfb8e0074e5a1bb6cbdd23f435eeab01`). Its percentages are not silently refreshed or raised by this documentation audit; a fresh code/CI audit on exact HEAD is required.
- Existing source-backed gaps are explicitly documented: Station Tree projection lacks Niagara-style Services, Graphics, History, Alarms, Schedules and Users/Roles branches; the existing Page Model is not yet connected to canonical Station Tree, transactional persistence, server-side RBAC, HTTP API and Published Runtime. UI icon mappings and menu cards do not close these gaps.
- Workbench branch evidence recorded in repository is branch-specific: its browser CI verifies UI contracts and simulator-to-browser behavior, not production C Worker → Rust Station Runtime admission. Published page preview remains demo/sample and Publish disabled pending backend chain.
- No readiness percentages were changed. No claim is made that code was built or CI was run during this audit.
- Added ADR-AVIC-012: each Niagara XML/profile must trace through source evidence → Rust model/store/API → shared HTML5 Workbench route → Published Runtime where applicable → tests and exact-SHA CI evidence. Unconnected layers remain GAP.

## 2026-12-14 — единый протокол продолжения и защиты контекста

- Причина: ранее была допущена путаница между `main`, документационной веткой и XML corpus; уже существовавшая работа была ошибочно представлена как незавершённый перенос.
- Создан обязательный протокол `docs/AVIC_SESSION_CONTROL_RU.md`: приоритеты источников истины, стартовый аудит Git/веток/PR/CI, проверка Niagara XML и прямых/транзитивных зависимостей, правила веток, доказательность readiness, checkpoint каждого сеанса.
- Протокол подключён из `docs/AVIC_PROJECT_STATE_RU.md` и `docs/niagara-workbench/INDEX_RU.md`; это единая стартовая точка, параллельный реестр не создаётся.
- Commits: protocol `8c31282136c77a802fdd3d95f9879c167e817c9d`; passport link `53f3fc03a2f7742bfc53fcc86d35f66542165080`; Niagara index link `18b4d57ac522dafa8ab00564ba843f35b49d33c4`.
- Проверка main HEAD после документальных изменений: `18b4d57ac522dafa8ab00564ba843f35b49d33c4`.
- Границы проверки: это документальная защита процесса, не CI/кодовая реализация; branch heads профильных веток и состояние всех PR/CI в рамках этого изменения не пересчитывались. Не повышать readiness.
- Следующий обязательный шаг перед кодовой задачей: выполнить checkpoint по `AVIC_SESSION_CONTROL_RU.md` для выбранной профильной ветки и актуального PR/CI.


## 2026-12-14 — Workbench live Point selection and Rust identity

- Продолжение PR #270, ветка `fix/niagara-web-pages-station-tree-validation-v2`; изменения не влиты в `main`.
- Исходная проверка CI run `49231708173` на HEAD `55d05126ce7df48969ec4617714afed310fbd2c6`: первый browser race test PASS; второй тест обнаружил два связанных дефекта Property Sheet — при повторном открытии проекта runtime snapshot очищался и при выборе Point повторно не запрашивался; canonical Rust Point ID не показывался отдельно от полного Navigator Node ID.
- В `web/engineering-tree/tree.js` добавлен ленивый запрос Station Runtime snapshot при выборе Point, если snapshot отсутствует в кэше. Ответ применяется только при совпадении view epoch, selection epoch, project и selected node; обновляются live значения в дереве и Property Sheet.
- В `web/engineering-tree/property-sheet.js` добавлено явное поле `Rust Point ID` с каноническим идентификатором из Point node ID.
- Commits: tree runtime selection `80536e92cdfa15f16681784e94fffc7d78d6f8be`; Point identity `d44f24c54ef4c752276c4055e4ca10f8a2d5fbd6`. Текущий PR head при записи: `d44f24c54ef4c752276c4055e4ca10f8a2d5fbd6`.
- CI на exact HEAD `d44f24c54ef4c752276c4055e4ca10f8a2d5fbd6`: Architecture Gate run `49233307447` PASS; HTML5 Engineering Tree runs `49233303432` (push) и `49233307493` (pull_request) ещё выполняются; Rust-only Release Guard, Modbus TCP/RTU и BACnet/IP workflows также выполняются. Это не является полным CI PASS.
- Readiness не повышалась. Отдельно: browser fixture проверяет UI/runtime API contract и native simulator response; не доказывает production C Worker → Rust Station Runtime admission.
- Next: дождаться HTML5 CI на exact HEAD, разобрать результат; затем проверить оставшиеся Rust/worker gates и обновить PR summary. Не вливать PR до полного требуемого набора PASS.


## 2026-12-14 — PR #270: Property Sheet regression fix and Station Graphics projection audit

- На HEAD PR #270 `d44f24c54ef4c752276c4055e4ca10f8a2d5fbd6` browser CI run `49233307493` выявил, что UI показывает `Rust Point ID` и его значение отдельными ячейками Property Sheet, тогда как тест ошибочно ожидал одну строку с двоеточием. Реализация интерфейса была корректной; исправлено только ожидание теста.
- Commit: `8af489215b887461ebed13ece9a1f6966a93b2e1`; assertion теперь проверяет последовательность label/value с пробельным разделителем. Push CI run `49234032190` на этом exact SHA запущен; на момент checkpoint job ещё выполнялся. PASS пока не заявляется.
- Повторная проверка исходников ветки уточнила прежнюю формулировку gap: Rust station_tree_api.rs уже строит persisted `Station → Graphics → Site → Folder → Page` projection из `WebApplicationDocument`; `TreeNodeKind` включает `GraphicsFolder`, `WebSite`, `WebFolder`, `WebPage`. Для этого есть Rust regression test `persisted_web_pages_are_projected_under_station_graphics`. Это реальная backend projection, а не только UI icons.
- При этом engineering_tree_service.rs пока формирует `PageValidationContext` с пустыми `graphic_document_ids` и `asset_ids`; комментарий к loader явно фиксирует, что canonical Graphics/Asset stores ещё не подключены. Поэтому полноценные graphics bindings/resources и Published Runtime не считаются завершёнными.
- station_model.rs на этой ветке содержит Station/Network/Driver/Device/Point и Discovery, но не typed Services/History/Alarms/Schedules/Users/Roles resources. Не добавлять пустые папки/иконки вместо моделей и persistence. Следующий backend slice — определить владельцев и durable contracts этих ресурсов, затем typed tree/API/RBAC и acceptance tests.
- Документы NIAGARA_STATION_AND_PX_REFERENCE_RU.md и compliance matrix содержат более ранний снимок backend gaps; это уточнение branch-specific и не повышает main readiness. Не переносить PR-ветку в main и не менять readiness без merge + exact-HEAD CI.


## 2026-12-14 — PR #270: preserve Page Editor during Navigator Point binding

- Exact test run `49234032190` on commit `8af489215b887461ebed13ece9a1f6966a93b2e1` still failed in the second browser scenario. The Rust Point ID assertion now passed; the next failure exposed a real UI event-boundary defect: `selectNode()` observed `avic:node-selected` being cancelled by the active Page Editor binding handler, but then unconditionally replaced `#detail-content` with the Property Sheet. This destroyed the active editor before the user could switch to End-user view.
- Fixed `web/engineering-tree/tree.js`: when a view/editor handles the cancellable selection event, keep that workspace mounted; only render the Property Sheet when no handler consumed the selection. Navigator selection, breadcrumbs, Inspector update and lazy Runtime refresh remain active.
- Commit: `d7fc1b660ef4fcd7136659bb9da672c01fa8859b`. HTML5 Engineering Tree CI run `49234364311` started on this exact SHA; status was in progress at checkpoint. No PASS claimed yet.
- This fixes a real interaction contract: selecting a Point while a Page Editor PointValue element is active must bind the canonical Point reference without navigating away from the editor. This is required for Niagara-like drag/select binding workflow.
- No readiness changes. PR #270 remains unmerged; the end-user Publish path remains disabled until canonical Graphics/Asset stores, RBAC, HTTP publication and Published Runtime are connected.


## 2026-12-14 — PR #270: точная граница Point Binding → Graphics

- Дополнительная проверка `point_binding_contract.rs` и `point_binding_store.rs` подтвердила разрыв: валидатор уже понимает `PointBindingConsumer::GraphicElement` и проверяет роль/направление/командуемость точки, но durable `StationBindingDocument.bindings` пока содержит только `FbdPointBinding { block_id, port_id }`. Следовательно, Graphic binding validation существует, а отдельное durable хранение привязок GraphicElement — нет.
- Следующий безопасный шаг не маскировать это расширением FBD binding под графику: ввести версионированный общий binding resource или отдельный `GraphicBindingDocument` с CAS/revision, canonical Point ID + point revision, graphic document/element/property identity, read/display vs command role, validation against Graphics/Asset catalogues, migration policy and tests. Командные роли обязаны оставаться за Rust Command Manager + RBAC/interlocks/audit; SVG/JS не пишет в Point напрямую.
- Это уточняет sequencing: сначала durable Graphics/Asset catalogues и Graphic binding persistence; затем evaluation/runtime projection and Published Runtime. Readiness unchanged.


## 2026-12-14 — PR #270: второй путь гонки Workbench устранён

- HTML5 CI `49234364311` на HEAD `d7fc1b660ef4fcd7136659bb9da672c01fa8859b` завершился FAIL: browser race test #2 прошёл выбор точки, но после асинхронного Runtime snapshot `refreshRuntimeForPoint()` безусловно вызывал `propertySheet.renderNodeDetails(node)`, заменяя активный Page Editor. Это была реальная регрессия, не ошибка ожидания теста.
- Исправлено в `tree.js`, commit `c876a8a8419bc60a0f5f82732e323974292b6575`: `selectNode()` передаёт флаг `!selectionHandled` в `refreshRuntimeForPoint()`, а отложенный Property Sheet render выполняется только когда выбор не был обработан активным редактором. Runtime snapshot и обновление статуса/дерева сохраняются.
- HTML5 CI push run `49234865933` запущен на точном HEAD `c876a8a8419bc60a0f5f82732e323974292b6575`; результат ожидается. Не объявлять исправление подтверждённым до browser regression PASS.
- На предыдущем HEAD `d7fc1b...` PR checks Architecture Gate, Rust-only Release Guard, KNX, Worker Data Plane SDK, Modbus TCP/RTU, Rust Supervisor и BACnet/IP завершились PASS; эти результаты не подменяют проверку нового HEAD.


## 2026-12-14 — PR #270: Navigator → Page Editor selection contract

- На HEAD `c876a8a...` второй browser regression показал, что событие выбора Point предотвращалось Page Editor, но binding UI не обновлялся. Причина: `view-manager.js` переносит содержимое `view.content` в активный `#detail-content`; mount-host после активации закономерно disconnected. Обработчик `presentation.js` ошибочно проверял `host.isConnected` и пропускал `render()`, хотя сам root остаётся подключённым в активной вкладке.
- Исправлено в `b0c14727e03db80eba15bc8c77d77c79b41cc420`: Page Editor обновляет собственный root при выборе Point без проверки disconnected mount-host. Сохранены две защиты: асинхронный Runtime snapshot не перерисовывает Property Sheet, если выбор обработан редактором; binding event обновляет именно активный editor root.
- HTML5 push CI run `49235045830` на новом HEAD выполняется. PASS не заявлять до завершения browser race regression и последующих frontend contract checks.


## 2026-12-14 — Modbus/BACnet XML сверка с AVIC PR #270

- По запросу пользователя выполнено сравнение Niagara XML reference с фактическим кодом PR #270 на HEAD `b0c14727e03db80eba15bc8c77d77c79b41cc420`. Полный cross-check сохранён в `docs/niagara-workbench/PROTOCOL_XML_TO_AVIC_CROSSCHECK_RU.md` в PR branch; audit commit `7f270340c8469f79715f3f3b83d0ea2bda087f29`.
- Modbus: XML families Core Client/Server, TCP/Gateway, TCP Slave, Slave, Async сопоставлены с `station_model.rs`, `modbus_mapping_contract.rs`, `native-workers/c-worker` и Rust admission gate. Подтверждены отдельные TCP/RTU C executables и read-only mapping/telemetry foundation. Не подтверждены typed persisted Client/Server/PollGroup/RegisterRange/Gateway/Slave/Async resources, Niagara manager bindings в HTML5, physical write/Server publish flow. Async нельзя классифицировать как TCP или RTU только по имени.
- BACnet: raw `bacnet-rt/ux/wb.xml` подтверждены в source-descriptors. XML содержит существенно более широкую модель: link layers IP/Ethernet/MS/TP, BDT/FDT/router, discovery jobs, BACnet objects/proxies, COV/poll workers, Trend Logs/history, alarms/events, schedules, file/time operations и contextual managers/editors. AVIC BACnet/IP C worker подтверждает ограниченный discovery + ReadProperty slice; MS/TP `main.c` всё ещё fail-closed exit 78. Full typed Station model/managers/OWS/AWS profile integration не подтверждены.
- В документе сохранена граница доказательств: BACnet raw XML есть; Modbus descriptors пока представлены recovered conversation/reference metadata, а не утверждением о полном raw XML архиве. Niagara dependencies не переносятся автоматически в AVIC и legacy `basicDriver-rt` не становится runtime base.
- Readiness не повышалась. Следующий кодовый шаг — versioned typed driver profile resources + XML contract tests, начиная с Modbus Core Client/Server и затем BACnet core object/link-layer model; далее contextual HTML5 managers через общий Workbench.

 
## 2026-12-14 — Modbus typed profile contract: first code slice

- В PR #270 добавлен Rust module `avic-engineering-core::modbus_profile_contract` (не UI mock): versioned profile document, revision binding to canonical Driver, profile types Client/Server/TCP Device/TCP Gateway/TCP Slave/Slave/Async, Client Poll Groups, Server Register Ranges.
- Validation checks Modbus manifest, driver revision, canonical Station Point references, Client ownership by the exact physical Driver, duplicate IDs/references, Unit ID, register space/range bounds and overlapping server ranges. TCP-specific profiles require IP transport. Generic Slave transport remains explicit; Async does not infer TCP/RTU.
- Tests added for canonical Client point reference, wrong Client point ownership, overlapping Server ranges, Async transport neutrality and TCP Slave IP shape.
- Commits: `f5e579294ea45be64dfd9585113359dda3dcfa02`, `151a80c885a4952225f4fe716322c81146006318`, `473fa6113c354eeb1c1f611d05fa46752242d612`. Cross-check document updated in PR branch commit `d6490a8baeadff2976d7bfce118e2dcdff775a95`.
- **Not yet integrated:** profile resources are not yet part of `EngineeringConfigurationSnapshot`/TransactionManifest, no production API/HTML5 managers consume them, Client Poll Group scheduler and Server register image are not implemented. Do not mark Niagara Modbus profile parity complete and do not increase readiness.
- Architecture Gate on code HEAD `473fa611...` passed; Rust-only Release Guard was running at last poll. HTML5 Engineering Tree, Modbus TCP/RTU and BACnet/IP workflows were still in progress. These workflows do not yet prove the new Engineering Core module compiles/tests; a dedicated cargo test of `avic-engineering-core` remains required.
