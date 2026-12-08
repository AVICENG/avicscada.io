# Атомарные изменения Station и зависимостей Point

Статус: **DESIGN REQUIRED BEFORE DELETE/UPDATE API**. Не считать текущий reverse index защитой от гонки.

## Почему одного lock недостаточно

Project Store и Point Binding Store используют общий OS lock, но Station и binding sidecar имеют отдельные current-файлы. Если обновить Station, а затем binding sidecar, отказ между двумя atomic replace оставит несогласованную пару. Обратный порядок создаёт зеркальную проблему. Один lock исключает конкурентного писателя, но сам по себе не делает несколько файлов одной атомарной транзакцией.

## Обязательный контракт

Любая операция, которая меняет или удаляет Point, FBD block/port либо Station, должна быть одним multi-resource commit:

1. Acquire общий cross-process Project Store lock.
2. Прочитать Project, Station и все binding current snapshots в одной критической секции.
3. Проверить CAS preconditions всех ресурсов.
4. Построить dependency index из сохранённых документов и versioned BlockTypeRegistry.
5. Сформировать полный proposed snapshot и проверить ссылки, точные типы, направления портов, owner и graph cycles.
6. Записать immutable snapshots всех затронутых ресурсов под единым Transaction ID.
7. Flush snapshots и transaction manifest.
8. Атомарно переключить единственный authoritative commit pointer на Transaction ID.
9. Вернуть успех только после durable flush commit pointer.

Читатели должны разрешать current resource set через committed manifest, а не независимо выбирать последний *.current.json. Незавершённый transaction ID не виден как committed. При старте Store проверяет manifest и завершает recovery: некоммитнутые snapshots остаются orphan; committed manifest всегда разрешает полный набор ресурсов.

## Защита от устаревших редакторов

- CAS включает Project revision, Application revision, Station document revision, Station revision, Binding revision и Point revision.
- Удаление Point запрещено, если reverse index возвращает хотя бы одну зависимость.
- Удаление FBD block/port запрещено, пока есть FBD binding или FBD-derived Point owner.
- Изменение типа/единицы/направления Point требует атомарного пересмотра всех зависимостей; автоматическое приведение запрещено.
- Rebind — отдельная команда с новым audit record и preview.
- При stale precondition вернуть conflict с перечнем изменившихся ревизий; не выполнять last-write-wins.

## Важная граница текущей реализации

Текущие DurableProjectStore и DurablePointBindingStore используют общий OS lock, но каждый публикует свой current-файл. Это защищает отдельные CAS-операции от одновременных писателей, но не обеспечивает crash-atomic commit нескольких ресурсов. PointDependencyIndex — производный индекс и preflight API; пока он не включён в multi-resource commit, он не является гарантией запрета удаления.

До реализации transaction manifest/commit pointer запрещено подключать destructive Point/FBD delete/update endpoints и показывать их как рабочие действия в HTML Workbench.

## Тесты до включения destructive API

- concurrent create binding vs delete Point: ровно одна операция commits;
- concurrent rebind vs delete FBD block: ровно одна операция commits;
- fault injection после каждого immutable snapshot write;
- fault injection до/после manifest flush и commit pointer replace;
- process kill + restart на каждом crash point;
- committed manifest всегда открывает согласованные Project/Station/Binding revisions;
- uncommitted transaction никогда не становится видимым;
- Windows и Linux filesystem acceptance;
- corrupt/missing manifest fail-closed;
- stale editor receives conflict and cannot overwrite committed state.

## Следующий порядок работ

1. Ввести transaction manifest и authoritative commit pointer в DurableProjectStore.
2. Перевести Project, Station и Point Binding current resolution на committed snapshot view с миграцией существующих файлов.
3. Подключить dependency index к commit validator.
4. Добавить crash/fault-injection тесты.
5. Только затем реализовать destructive API, RBAC/audit и HTML actions.
6. После транзакционной основы добавить Rust Graphics Document как отдельный типизированный ресурс с Point references.
## Реализация транзакционного примитива (текущий PR)

Добавлен `rust/avic-engineering-core/src/transaction_manifest.rs` и экспортирован модулем `transaction_manifest`.

Реализовано в коде:
- `TransactionManifestStore` хранит полный неизменяемый набор снимков ресурсов в одном manifest-файле;
- `configuration.current.json` — единственный pointer на committed Transaction ID;
- CAS по ожидаемому parent Transaction ID под общим `.avic-project-store.lock`;
- manifest fsync + атомарная замена commit pointer; Unix directory fsync и Windows MoveFileEx WRITE_THROUGH;
- orphan manifest не виден через `load_current`; отсутствие/повреждение manifest за committed pointer приводит к fail-closed;
- проверка schema, transaction/resource identity, размера manifest и каждого ресурса;
- тесты на полный набор ресурсов, CAS, orphan manifest, дубликаты/лимиты, конкурирующие commit, отсутствующий committed manifest и повреждённый pointer.

**Граница реализации:** этот транзакционный примитив пока не подключён к `DurableProjectStore`, `DurablePointBindingStore` и их существующим `*.current.json` readers/writers. Это ещё не миграция канонического хранения и не гарантия атомарности действующих Project/Station/Binding операций. До миграции readers/writers destructive API запрещены. Следующий этап — единый `TransactionalEngineeringStore`, миграция существующих данных и переключение всех чтений через committed manifest.
## Typed TransactionalEngineeringStore (следующий интеграционный слой)

Добавлен `rust/avic-engineering-core/src/transactional_engineering_store.rs`, экспортирован из `lib.rs`.

Реализован typed aggregate `EngineeringConfigurationSnapshot`: canonical Project + все Station documents + FBD binding documents. Перед публикацией:
- Project и Station проходят штатные `encode_*_document` validators;
- проверяется принадлежность Station документу Project и совпадение Application revision;
- проверяется уникальность Station document и binding resource;
- каждый Binding обязан ссылаться на существующий Project/Application/Station;
- `PointDependencyIndex` строится для каждой Station по её собственному binding snapshot, проверяя Point revision, port direction/type/unit и все сохранённые ссылки;
- все ресурсы записываются одним `TransactionManifestStore` commit pointer;
- чтение повторно декодирует и валидирует весь агрегат, включая revision/resource identity.

Добавлены typed-store тесты: commit/reopen всего набора Project+Station+Binding, stale binding не публикуется, stale parent не перезаписывает поколение.

**Граница миграции:** `TransactionalEngineeringStore` теперь интегрирует typed engineering documents с новым manifest store, но существующие публичные методы `DurableProjectStore` и `DurablePointBindingStore` пока продолжают обслуживать legacy current-файлы. Они ещё не делегируют чтение/запись новому store. Поэтому нельзя заявлять, что все существующие Workbench/API операции уже используют транзакционный формат. Следующий шаг — read-only legacy importer и контролируемая миграция Project/Station/Binding в manifest, затем переключение сервисов на новый store с rollback plan.

## Процедура одноразового импорта legacy snapshot

В TransactionalEngineeringStore добавлен метод import_legacy_snapshot(transaction_id, snapshot, actor, registry).

Это **не автоматический сбор** из нескольких *.current.json: метод принимает уже собранный оператором/миграционным координатором согласованный EngineeringConfigurationSnapshot. Он разрешён только при отсутствии текущего Commit Pointer; публикация выполняется с expected_parent=None, поэтому конкурирующий первый commit не может быть молча перезаписан.

Обязательный cutover runbook:

1. Перевести Engineering API/Workbench в режим обслуживания; запретить Project, Station и Binding writes, deployment и destructive операции.
2. Убедиться, что все legacy writers остановлены; не ограничиваться скрытием кнопок UI.
3. Считать Project и все его Station documents; проверить соответствие Application revisions.
4. Считать Binding documents для каждой пары Project/Application/Station; проверить identity и все preconditions.
5. Собрать один EngineeringConfigurationSnapshot; не смешивать снимки из разных моментов времени.
6. Вызвать import_legacy_snapshot с уникальным Transaction ID и операторским Actor.
7. Повторно открыть store и выполнить verify() + load_current(registry); сверить количества и ревизии Project, Applications, Stations, Points и Bindings с исходным manifest отчётом.
8. Только после проверки переключить все read paths на TransactionalEngineeringStore; затем включить writes через новый transaction coordinator.
9. Сохранить legacy файлы и резервную копию неизменными до завершения rollback window и приёмочных тестов.

При любой ошибке до подтверждения переключения оставить систему в maintenance/read-only, не пытаться автоматически продолжить частичную миграцию. Повторный импорт поверх уже созданного Commit Pointer запрещён; исправление выполняется отдельной новой транзакцией с правильным parent либо документированным rollback.

**Не реализовано:** общий maintenance/fencing механизм для всех legacy writers; единая блокировка, удерживаемая от legacy read до commit; автоматическое перечисление всех binding-файлов; backup/restore orchestration; атомарное переключение HTTP/API read-write services; проверка реального проекта на копии production data. Поэтому этот метод — guarded import primitive, а не готовая production migration command.
