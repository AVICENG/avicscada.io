# Каноническая точка: FBD ↔ Graphics

Статус: **FBD CONTRACT IMPLEMENTED / FBD BINDING PERSISTENCE IMPLEMENTED IN CORE / ENGINEERING HTTP API AND ARTIFACT-DEPLOYMENT INTEGRATION NOT VERIFIED / GRAPHICS PERSISTENCE NOT IMPLEMENTED / ACCEPTANCE PENDING**.

## Цель

Свести дерево, FBD/Wiresheet и Graphics/PX к одной модели Point. Это соответствует инженерному рабочему процессу Niagara Workbench: инженер выбирает оборудование/точку в дереве, использует точку в логике и повторно использует её в графической странице. В AVIC сохраняется собственная Rust-модель и API; это не заявление о совпадении внутренних реализаций Tridium.

## Каноническая идентичность

Физическая или виртуальная точка существует ровно один раз в StationDomainDocument.stations[].points[].

Идентичность в API и binding request:
- Project ID + Project revision;
- Application ID + Application revision;
- Station ID + Station revision;
- Station document revision;
- Point ID + Point revision.

PointOwner остаётся владельцем/происхождением точки:
- Physical — точка принадлежит подтверждённому Device/Driver/Network;
- Virtual — виртуальная точка;
- FbdDerived — точка является выходом конкретного FBD block/port в конкретном Application.

FBD и Graphics не создают копии Point, не присваивают новые Point ID и не переносят в себя физический адрес или live value.

## Два типа потребителей

### FBD/Wiresheet

FbdInput ссылается на Application ID + Block ID + Port ID. Контракт проверяет:
- блок существует в каноническом Application graph;
- порт существует в точной версии Block Type Registry;
- порт имеет направление Input;
- scalar и unit совпадают строго, включая единицы измерения;
- source Point не является write-only;
- FBD-derived output не может повторно входить в тот же Application через Point binding: внутриграфовые связи обязаны оставаться явными GraphConnection, чтобы не обходить анализ циклов;
- все ожидаемые Project/Application/Station document/Station/Point revisions совпадают.

Выход FBD публикуется как канонический Station Point с PointOwner::FbdDerived { application_id, block_id, port_id }. Для него проверяется, что ссылка ведёт на существующий Output port, а тип совпадает. Это не отдельная копия выхода в графике.

### Graphics / PX

GraphicElement ссылается на Application ID + Page ID + Element ID и указывает роль:
- Display — отображение значения;
- Animation — анимация/состояние символа от значения;
- CommandTarget — поверхность запроса команды.

Тип элемента берётся из проверенного widget/port descriptor. Он не выводится из подписи или значения в браузере. Для Display/Animation запрещена write-only точка. Для CommandTarget требуется writable Point с направлением Output/Bidirectional. Сам Graphics widget не пишет напрямую: запрос команды должен идти только через Rust Command Engine, с RBAC, lease/authority, arbitration/fencing, generation, quality и interlock.

## Реализация текущего среза

rust/avic-engineering-core/src/point_binding_contract.rs:
- типизированный PointBindingRequest;
- раздельные preconditions Project, Application, Station document, Station и Point;
- строгая проверка source Point;
- проверка FBD input ports по Block Type Registry;
- проверка FBD-derived Point против output port;
- единый type checker для Graphics display/animation/command targets;
- строгая конвертация стабильных Station unit codes в FBD Unit; неизвестная единица отклоняется;
- запрет прямого command/write пути из Graphics;
- запрет скрытого feedback ребра FBD output → Point binding → FBD input в том же Application.

Модуль `point_binding_contract.rs` является чистым контрактом/валидатором и сам не хранит bindings. Для FBD bindings в Engineering Core уже существуют `DurablePointBindingStore` (load/create/CAS save/history с revision checks) и `TransactionalEngineeringStore` (Project + Station + Binding aggregate под одним manifest generation; dependency index пересобирается при commit и load). Это подтверждает наличие persistence foundation, но само по себе не доказывает, что все production read/write маршруты, Station Artifact build и Deployment Stage/Activate используют именно этот aggregate snapshot. В текущем срезе `EngineeringTreeReadService` получил `new_transactional(...)` и читает Project + все Station documents из одного committed manifest snapshot; добавлен тест дерева, поиска и Point catalog на transactional store. Legacy-конструктор `EngineeringTreeReadService::new(DurableProjectStore, ...)` теперь доступен только в `cfg(test)`: production-сборка Engineering Core не может создать дерево из legacy current-file store. Это compile-time migration guard, но не доказательство наличия/переключения внешнего Production Host: в текущем PR отдельный запускаемый Workbench host/composition root не обнаружен. В HTTP API добавлены явные composition helpers `router_with_transactional_store(...)` и `router_with_transactional_store_and_runtime_registry(...)`, чтобы новый host мог собрать дерево только из committed snapshot, сохранив независимый Runtime overlay. Fixture основных HTTP read/auth tests переведён на `TransactionalEngineeringStore` и `router_with_transactional_store(...)`, поэтому реальные запросы к дереву в этих тестах теперь проходят через committed snapshot, а не legacy project store. Найденный в этом репозитории production host/composition root пока не подтверждён и не переключён на эти helpers; следовательно, фактический HTTP Workbench пока нельзя считать мигрированным. Добавлен `TransactionalEngineeringStore::compile_current_station_applications(...)`: он загружает один committed snapshot, компилирует каждый Station execution context с его собственными bindings и возвращает IR вместе с snapshot generation и Project/Application/Station revisions. На этой основе добавлен `StationArtifactDraft`: детерминированный unsigned FBD Station artifact candidate с сериализуемым IR, точными Point bindings, source snapshot generation, Project/Application/Station revisions, отдельным monotonic deployment generation, content-addressed `Artifact ID` и SHA-256 digest. `verify_digest()` проверяет неизменность payload; regression tests покрывают повторяемую идентичность, изменение generation и tampering. В `avic-system-runtime/src/station_deployment_envelope.rs` добавлен `StationDeploymentEnvelope`: он принимает только sealed `VerifiedStationManifestSet`, сверяет Installation/Project/Station и deployment generation с FBD Artifact, требует разрешения каждого FBD Point binding в точном verified Worker Point catalog, включает fingerprint manifest set и формирует собственные content-addressed envelope ID/SHA-256. Добавлены тесты на успешную стыковку, незапечатанный набор, отсутствующий Point, несовпадение generation и изменение payload. Подпись deployment envelope реализована через `SignedStationDeploymentEnvelope`: Ed25519 подпись покрывает domain-separated bytes с Envelope ID, digest и payload; проверка использует `verify_strict`, проверяет schema/algorithm/key ID, и отклоняет неизвестный ключ, изменённый payload и неверную подпись. Передавать сюда разрешено только отдельный deployment-authority key map, не Worker signing keys. Список `trusted_keys` в `SignedStationDeploymentEnvelope::verify()` должен формироваться только из отдельного deployment-authority trust store; API не должен передавать сюда Worker signing keys. Защищённое чтение/ротация deployment public keys и production composition этого trust store пока не подключены. Несмотря на наличие подписываемого envelope и криптографической проверки, это ещё не deployable Station Artifact: не подключены production deployment trust-store loader/rotation, target capability validation, monotonic Station deployment-generation allocator, подтверждение активации всеми Workers и Station Runtime, rollback всего предыдущего поколения и production host integration. В `avic-system-runtime` уже существует `FsStationArtifactManifestResolver`, который проверяет подпись/digest и scope отдельных Worker manifests, а `VerifiedStationManifestSet` собирает проверенные manifests в один Station scope. Новый FBD `StationArtifactDraft` нельзя подменять этим механизмом или обходить его: следующий интеграционный шаг — связать draft с digest запечатанного Worker manifest set, проверить target/runtime compatibility и подписывать единый deployment envelope доверенным deployment service. Binding write API и реальная host/deployment integration остаются неподтверждёнными. Существующий `StagedStartDriverInstance` в `host_control.rs` — это двухфазный lifecycle отдельного Worker (READY → Runtime binding/endpoint → RUNNING → ledger Active) с compensating rollback. Это нельзя считать Station Artifact Stage/Activate: атомарного оркестратора на всю Station с единым Artifact ID/Generation пока нет. Для него нужен отдельный durable Station deployment journal; существующий `HostGenerationLedger` индексирован по `LedgerInstanceKey` конкретного driver instance и не должен использоваться через фиктивный driver ID. До подтверждения сквозной интеграции нельзя объявлять binding workflow завершённым. Пока нет Rust Graphics document/element store, существование Page ID и Element ID должно быть подтверждено вызывающим сервисом по доверенному сохранённому Graphics snapshot; текущий валидатор не может подтвердить их существование самостоятельно.

## Station deployment: подпись и fenced lifecycle (новый срез)

В `avic-system-runtime/src/station_deployment_envelope.rs` добавлен `SignedStationDeploymentEnvelope` с Ed25519: подпись включает domain separator, Envelope ID, digest и точные сериализованные payload bytes. Проверка выполняется только по отдельной карте доверенных Deployment Authority public keys; ключи подписи Worker manifests не должны переиспользоваться для Station deployment. Закрытый ключ передаётся подписывающей стороне извне и не хранится в Engineering Core или Runtime.

Добавлен детерминированный `StationDeploymentLedger` с переходами Stage → Activate → Confirm и ограниченным Rollback до Confirm. Stage проверяет подпись, Installation/Project/Station и монотонность Generation относительно активного. Activate запрещён без staged поколения; Confirm фиксирует новое состояние; Rollback возможен только для ещё не подтверждённой активации и при наличии предыдущего поколения.

Durable journal (новый срез): в `avic-system-runtime/src/station_deployment_journal.rs` добавлен `StationDeploymentJournalStore`. Он хранит полный SignedStationDeploymentEnvelope в Stage record, пишет последовательные checksum-защищённые события Stage/Activate/Confirm/Rollback, использует эксклюзивную блокировку, ограничение размера, восстановление после оборванного последнего record и fail-closed при повреждении завершённой записи. Событие подтверждается вызывающему коду только после `write_all + sync_all`; при неоднозначной ошибке append live store отравляется. После перезапуска события воспроизводятся с повторной проверкой подписи и целевого Installation/Project/Station. Незавершённая Activated транзакция остаётся Activated — автоматического Confirm нет. Generation high-water mark не откатывается при Rollback, поэтому повторное использование поколения запрещается. Добавлены тесты восстановления Confirmed, сохранения unconfirmed activation, exclusive lock, torn-tail recovery и checksum corruption.

Граница готовности: это локальный single-writer durable journal, но ещё не HA consensus/epoch fencing между двумя контроллерами, не сетевой 2PC и не интеграция с Rust Supervisor/Station Runtime. Supervisor epoch сейчас локален конкретному host; его нельзя выдавать за межконтроллерный lease/epoch. До production deployment нужны распределённое владение/lease с fencing token, target capability/module validation, проверка Worker и Station Runtime readiness до Activate, recovery policy для Activated после failover, backup/restore orchestration и отказные тесты на Windows и Linux. Не выдавать этот модуль за готовое промышленное Stage/Activate.

## Что ещё обязательно до функционального редактора

1. Подключить production Engineering read/write API к `TransactionalEngineeringStore`; проверить, что обычный Project/Station/Binding editor не пишет параллельно в legacy sidecar и не читает смешанные поколения.
2. Подключить `compile_current_station_applications()` к Station Artifact builder; сформировать immutable artifact с Artifact ID, digest/signature и pinned Generation; доказать Stage/Activate/rollback path и запрет Stage при незакрытых required inputs.
3. Проверка занятости FBD input должна быть Station-scoped: один и тот же Application graph может исполняться в разных Station-контекстах, где один и тот же вход связывается с разными локальными Point. `PointDependencyIndex::build` и `compile_station_application` валидируют bindings отдельно для каждой Station; повторное занятие порта внутри одной Station отклоняется. Regression test подтверждает, что два Station могут независимо связать один и тот же Application input и каждый контекст отдельно компилируется. Это сохраняет изоляцию точек и runtime-контекстов; глобальный запрет между Station был бы ошибкой.
4. Реализовать Rust Graphics document/element persistence, стабильные Page/Element IDs и проверку их существования при binding commit.
5. Реализовать Engineering HTTP API: authorized project/application/station reads, Point detail, binding references, typed consumer descriptors и транзакционные mutations с RBAC, CAS revisions и audit.
6. Сервис зависимостей Point: список ссылок из FBD, Graphics/PX, alarms, history, schedules и других consumers. Удаление Point запрещено при наличии ссылок; сначала preview всех зависимостей.
7. HTML Workbench: открыть Point из дерева → FBD page/port; из FBD port → canonical Point; из Graphics element → тот же Point; backlinks и breadcrumbs.
8. Один общий Point Property Sheet; live value/quality показываются отдельным Runtime overlay и не записываются в конфигурацию.
9. Runtime rendering Graphics читает Point Runtime snapshot/subscription. Command widgets обращаются к Command API, никогда к Worker.
10. Тесты persistence/restart, concurrent edit, stale revisions, broken references, type/unit mismatch, unauthorized user, deleted Point in use, generation replacement, FBD/Graphics round-trip, duplicate consumer внутри одной Station и независимую компиляцию одинакового Application input для разных Station.

## Niagara 5 ориентир и границы сравнения

Сверяем пользовательский инженерный цикл и функциональные категории Workbench: Nav tree, Property Sheet, Wiresheet, PX/Graphics, palette, point references, cross-navigation, validation, dependency awareness и runtime value presentation. Не копируем закрытую реализацию Tridium и не утверждаем, что знаем внутренние механизмы Niagara 5, которые не опубликованы.

## Niagara Workbench parity checklist для взаимодействия редакторов

Публичные материалы Tridium подтверждают следующие инженерные workflow и элементы интерфейса; это reference по наблюдаемому поведению, не утверждение о закрытых внутренних механизмах Niagara 5:

- Nav Tree ↔ Wire Sheet: Sync Tree / Show on Wire Sheet, чтобы переходить от выбранного объекта к его представлению и подсвечивать контекст.
- Search Sidebar ↔ Wire Sheet: поиск точек/объектов и drag-to-link; направление входящей/исходящей связи определяется точкой подключения, затем инженер подтверждает типизированную связь.
- Group linking: множественный выбор в Nav/Search/Wire Sheet для нескольких data/relation links.
- Graphics/PX: Bound Ords, Widget Tree и Px Properties должны быть отдельными согласованными панелями; выбор виджета показывает его bindings и свойства.
- Graphics binding: отображаемый объект ссылается на реальный Station object/Point, а не на локальную копию его значения.

Для AVIC дополнительно обязательны:
- двойной переход Point → все FBD consumers и Point → все Graphics consumers;
- FBD input port → исходный Point и его Property Sheet;
- Graphics element → тот же Point, его FBD consumers и physical owner;
- поиск по Point ID, label, equipment path и consumer;
- multi-link wizard проверяет типы и ревизии до сохранения;
- Preview зависимостей перед удалением/переносом Point;
- изменение/удаление Point блокируется, пока ссылки не удалены или не перепривязаны;
- template-relative bindings должны разрешаться через явный template instance context, без угадывания по имени.

Публичные reference:
- Tridium Niagara 5 feature overview: https://www.tridium.com/us/en/Learn/about-us/niagara-timeline
- Tridium Engineering Tips & Tricks (NS2024), Wire Sheet tools, Search Sidebar Linking, Sync Tree and multi-link workflow: https://www.tridium.com/content/dam/tridium/en/documents/events/ns24/PW2-EngineeringTipsAndTricks.pdf
- Tridium NF25, Effective Modeling, Graphics related data / Bound Label binding examples: https://www.tridium.com/content/dam/tridium/en/documents/niagara-forum-2025/technical/tri-NF25_Technical_Understanding_the_Benefits_of_Effective_Modelling.pdf

Tridium currently publicly lists for Niagara 5 a modernized Java 25 foundation, Workbench UI/UX enhancements including Dark Mode, signed software modules/program code, remote Niagara access through Workbench and remote software management. These are the explicit Niagara 5 platform-level comparison points; the detailed cross-editor workflows above are taken from public Tridium Workbench engineering materials and must not be mislabeled as newly introduced Niagara 5 internals.

## Статус

| Уровень | Статус |
|---|---|
| Canonical Point source model | Есть в Rust Station Model |
| FBD graph + versioned port registry | Есть в Rust Engineering Core |
| FBD-derived Point identity | Есть в Rust Station Model |
| Shared typed binding validator | Реализован в этом срезе |
| FBD binding persistence (sidecar + aggregate manifest store) | Реализовано в Core; production API/deploy integration pending |
| Rust Graphics document/element model and page/element identity validation | Не реализовано |
| Atomic aggregate persistence / CAS | Aggregate manifest commit реализован; HTTP mutation API + end-to-end audit pending |
| HTML cross-navigation and editors | Не реализовано |
| Runtime Graphics renderer / command widget | Не реализовано |

Не считать этот контракт завершённым сквозным Point ↔ FBD ↔ Graphics workflow до реализации и приёмки всех незакрытых пунктов.
