# AVIC Web Application / Published Runtime — gap analysis against Niagara

Дата: 2026-12-13  
Проверенная ветка: `work/niagara-workbench-html5`  
Проверенный HEAD: `c42668b49fc125802aa02029f19383ea358c6cbe`

## Краткий вывод

В AVIC уже существуют три отдельные основы:
1. типизированная Rust-модель Web Application и immutable Published Page Snapshot;
2. durable revisioned Web Application Store с CAS, publication pointer, immutable history и rollback;
3. HTML Page Builder и отдельный Graphics Editor.

Но эти основы пока не собраны в один end-to-end контур. Frontend Page Builder обращается к legacy API paths, которых нет в текущем Rust Engineering API. Текущий Rust API содержит Tree/Runtime/Discovery routes и не подключает Web Application Store. В текущем Rust Host нет Published Runtime route. Поэтому кнопки Save/Publish в HTML не являются доказательством реальной работы с Rust backend.

## 1. Что уже есть — подтверждено кодом

### 1.1 Typed page model
Файл: `rust/avic-engineering-core/src/web_application.rs`

Подтверждено:
- `WebApplicationDocument`: station-scoped tree и revision.
- `WebPageNode`: Site / Folder / Page.
- `PageDocument`: размер, elements, graphic document IDs.
- `PageElement`: типизированные элементы, геометрия, optional Point/Graphic/Asset references.
- `PageValidationContext`: допустимые Point IDs, Graphic IDs, Asset IDs.
- Validation: unique IDs, parent constraints, sibling slug uniqueness, station ownership, page size, geometry, Point/Graphic/Asset references, safe links.
- `FrozenGraphicSnapshot`: payload + SHA-256 verification.
- `PublishedPageSnapshot`: immutable publication payload, source revision, frozen Graphics, SHA-256.

Граница: модель не является HTML/JS runtime и сама не исполняет произвольный код страницы. Это хорошо для безопасного operator runtime, но текущий визуальный редактор использует более широкий layout/html/css/javascript shape; потребуется явное сопоставление/миграция, а не неявное отбрасывание полей.

### 1.2 Durable store
Файл: `rust/avic-engineering-core/src/web_application_store.rs`

Подтверждено:
- durable station-scoped document revisions;
- revision CAS для Save;
- общая OS lock file `.avic-project-store.lock` с Project/Station transactional store;
- immutable revision envelopes;
- publication pointer и immutable publication revisions;
- snapshot digest verification;
- Resolve current publication;
- rollback создаёт новую publication revision и сохраняет старую историю;
- тесты на create/load/save, stale editor conflict, invalid Point reference, publication, rollback.

Граница: store — persistence layer, не HTTP API. Unpublish tombstone реализован, но HTTP route и audit integration ещё отсутствуют. Также нет полного API tree mutation (create Site/Folder/Page, rename/move/delete).

### 1.3 Graphics
Файл: `avic_core/ui/static/graphics.html`; документы ветки `work/niagara-graphics-mnemoschemes`.

Подтверждено:
- отдельный визуальный Graphics Editor;
- SVG symbol library/import, canvas, elements, bindings;
- Graphics Binding Engine DEV98 описывает Point ID binding, value/label/spectrum/status/hyperlink, converters, quality degradation;
- setpoint/action не выполняют field write и fail closed до Command Manager;
- в документе указан будущий API `GET /api/graphics/{document_id}/bindings/evaluate`.

Граница: в целевой ветке не обнаружен соответствующий Rust Graphics document store/service/API route. Наличие HTML Editor и описания DEV98 не подтверждает сохранение и runtime evaluator на Rust.

## 2. Что не соединено

### 2.1 Page Builder использует несовместимые с текущим Rust API paths

Файл: `avic_core/ui/static/pages.html`.

Frontend вызывает:
- `GET /api/projects/tree`
- `GET /api/stations/{station_id}/web-pages`
- `POST /api/web-pages`
- `GET/PUT/DELETE /api/web-pages/{id}`
- `POST /api/web-pages/{id}/publish`
- `POST /api/web-pages/{id}/unpublish`
- `POST /api/web-pages/{id}/rollback`
- `GET /api/stations/{station_id}/graphics`
- `GET /api/engineering/points`
- `GET /api/engineering/points/runtime`

Проверенный `rust/avic-engineering-api/src/lib.rs` не содержит ссылок на `web_application`, `/api/web-pages`, `/published/` или `/api/graphics`. Его router содержит Engineering Tree read routes, Runtime points, Supervisor workers и Discovery inbox/accept routes.

Следствие: текущий Page Builder frontend нельзя считать подключённым к Rust Engineering API. Требуется либо Rust compatibility API для этого контракта, либо согласованная миграция frontend на новый versioned typed API. Не подключать UI к несуществующим endpoint и не выдавать 404 за готовую функцию.

### 2.2 Host не монтирует Page Store и Published Runtime

Файл: `rust/avic-engineering-host/src/lib.rs`.

Подтверждено:
- Host открывает и проверяет Transactional Engineering Store.
- Host строит authenticated Workbench API router.
- Host отдаёт HTML/CSS/JS оболочки и editor scripts.
- middleware получает identity через доверенный `EngineeringAuthenticator`, добавляет audit events и fail-closed при ошибке.

Не найдено:
- открытие `DurableWebApplicationStore` в composition root;
- Web Application API router;
- `/published/{station_id}/{page_path}` route;
- operator-specific authentication/session policy;
- operator runtime polling / command endpoint для published pages.

### 2.3 Модель данных Page Builder и typed Rust model расходятся

HTML editor содержит layout fields и code tabs (HTML/CSS/JS), тогда как typed Rust PageDocument использует PageElementKind, geometry, Point ID, Graphic ID, Asset ID. Необходимо принять один canonical schema:
- предпочтительно типизированные PageElement/Widget descriptors;
- никаких произвольных inline scripts в Published Runtime;
- HTML/CSS допускаются только как ограниченные/sanitized presentation assets, если будет доказана необходимость;
- команды никогда не выполняются JavaScript напрямую, только Rust Command Engine.

## 3. Целевая связка модулей

```text
Niagara XML module graph
  ├─ baja / security / web runtime / Workbench UX
  ├─ pxEditor / gx / hx / template modules (по фактическим XML)
  └─ component/type/view dependencies
           ↓ mapping + evidence
AVIC shared Workbench shell
  ├─ Repository / Web Application tree
  ├─ Page Builder
  └─ Graphics Editor
           ↓ typed API + stable IDs + revision CAS
Rust Engineering Core
  ├─ Transactional Project/Station snapshot
  ├─ WebApplicationDocument + DurableWebApplicationStore
  ├─ GraphicsDocument + GraphicsStore + Binding evaluator [не найдено в текущей ветке]
  ├─ canonical Point/Signal Runtime
  ├─ Security/RBAC/Audit
  └─ Publish snapshot builder
           ↓ immutable snapshot
Published Operator Runtime
  ├─ public page route, protected by operator session/policy
  ├─ static widget renderer, frozen graphics assets
  ├─ read-only live Point values + quality + timestamps
  └─ commands through Rust Command Engine only
```

## 4. Следующие implementation gates

### Gate 1 — Graphics canonical model/store
- Найти/свести существующую Graphics model и DEV98 evaluator с Rust canonical Point contract.
- Добавить durable Graphics store с revision CAS и immutable snapshot.
- Запретить write path из Editor/Renderer.
- Добавить quality and binding evaluator tests.

### Gate 2 — Web Application API
- Добавить Rust router, принимающий trusted EngineeringPrincipal.
- Scope separation: page read, page configure, page publish, page delete.
- Load Point IDs из того же committed Project/Station generation.
- Load Graphic IDs/assets из соответствующих Rust stores, не из client-supplied list.
- Create/list/get/save tree and page operations; CAS revisions.
- Publish snapshot from same committed generation, including exact frozen Graphics snapshots.
- Unpublish as audited CAS tombstone/disable pointer; rollback as new publication revision.

### Gate 3 — Published Runtime
- Отдельный `/published/{station}/{site/path}` resolver.
- Resolve только current immutable publication; fail closed on digest mismatch.
- Operator session/auth policy distinct from engineering UI; no unauthenticated engineering API.
- Render typed widgets; no arbitrary script execution.
- Read-only live values with GOOD/BAD/STALE/COMM_LOST quality and timestamps.
- Operator commands through RBAC + Command Engine + interlocks + confirmation + audit.

### Gate 4 — Frontend integration
- Remove stale legacy endpoint assumptions from `pages.html`.
- Use the Rust API contract only.
- Make save/publish/rollback controls reflect actual server state.
- Published page opens in a separate operator surface without Workbench tree/Inspector/docks.
- Test with real Station Point Runtime, not hardcoded demo values.

## 5. Acceptance tests before claiming readiness

1. Page tree create/list/rename/move/delete is persisted and station-scoped.
2. Save page with canonical Point ID; stale revision returns 409 and no data loss.
3. Invalid Point/Graphic/Asset ID is rejected server-side.
4. Publish stores immutable snapshot and digest; modifying draft does not mutate publication.
5. Digest tampering blocks Published Runtime.
6. Rollback creates a new revision and preserves all prior snapshots.
7. Unpublish removes operator visibility without deleting immutable history.
8. Operator session can read only granted published station/site.
9. BAD/STALE/COMM_LOST quality is visible and disables unsafe animation/commands.
10. No browser route can directly write a Point/worker; all commands go through Rust Command Engine.
11. Engineering Workbench session and operator session are tested independently.
12. Linux + Windows CI on exact commit SHA.

## 6. Readiness

No percentage assigned here. File presence and unit tests in core do not prove API/Host/Operator end-to-end behavior. Current evidence supports a typed core and durable store foundation; the full Niagara-equivalent Web Application workflow remains NOT VERIFIED until all gates and acceptance tests pass.


## 7. Progress update — commit e12083e

В `web_application_store.rs` добавлено:
- `PublicationTombstone` с идентификаторами Station/Page, отключаемой publication revision и actor;
- `unpublish(station_id, page_id, expected_publication_revision, actor)` с CAS под общей project lock;
- `resolve_published` теперь fail-closed для публикации, отключённой tombstone;
- публикация более новой revision снова становится доступной, не удаляя старые snapshot;
- два теста: unpublish + republish и stale unpublish rejection.

**Evidence:** commit `e12083ebf17041564edb0a9f0bf5d5961465c48a`. GitHub Actions push-run для этого commit не вернул workflow runs; cargo test здесь не запускался. Поэтому это code change + test cases added, но не verified PASS.
