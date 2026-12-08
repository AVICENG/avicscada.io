# Персистентность связей Point ↔ FBD

Статус: **FBD BINDING SIDE-CAR STORE IMPLEMENTED / CI AND FULL ACCEPTANCE PENDING**.

## Решение

Связи FBD input с каноническими Station Point сохраняются как отдельный версионируемый ресурс Station Binding Document рядом с StationDomainDocument. Не добавлять поля в `Application` и не помещать физические Point или live values в FBD graph.

Причины:
- `Application` и `StationDomainDocument` уже имеют независимые ревизии и отдельные durable snapshots;
- изменение FBD графа и изменение состава/типа Point — разные инженерные операции;
- добавление обязательного поля в существующие структуры с `deny_unknown_fields` ломает старые документы и многочисленные Rust struct literals;
- отдельный ресурс позволяет ввести собственную схему, миграцию и CAS без массового изменения существующих Project/Station документов.

Это не второй владелец Point: ресурс содержит только ссылки на Point ID и consumer identity.

## Модель ресурса

`StationBindingDocument`:
- `schema_version`;
- `project_id`, `application_id`, `station_id`;
- `revision`;
- `project_revision`, `application_revision`, `station_document_revision`, `station_revision`;
- упорядоченный список `FbdPointBinding`.

`FbdPointBinding`:
- стабильный `binding_id`;
- `point_id`;
- `block_id`;
- `port_id`;
- Actor хранится в immutable `StationBindingRevisionRecord`, а не принимается из полей binding/browser payload.

Состав Point, его физический адрес, протокольный объект, тип и live value сюда не копируются. Тип всегда разрешается из канонического Station Point и точной версии BlockTypeRegistry.

## Хранение и атомарность

Ресурс реализован в `point_binding_store.rs` как `DurablePointBindingStore`. Он использует тот же `.avic-project-store.lock` и те же hex-encoded ключи Project/Station, что и `DurableProjectStore`. Ресурс хранится в отдельном current-файле и immutable revision-файлах:
1. общий cross-process store lock;
2. проверка текущего Project + Application + Station snapshot;
3. проверка всех expected revisions;
4. валидация каждой связи через общий `validate_point_binding`;
5. запрет дублирующих consumers (один FBD input port — не более одной внешней Point binding);
6. проверка, что FBD-derived output остаётся явным GraphConnection, без скрытого feedback;
7. запись immutable revision snapshot;
8. atomic replace current pointer/document;
9. fsync/replace semantics платформенного DurableProjectStore.

При конфликте CAS возвращается Conflict; автоматическое перетирание или last-write-wins запрещены. Если current-файл заменён неуспешно, orphan revision выше current не считается committed.

## Согласованность при изменениях

- Изменение Project/Application/Station/Point ревизии делает binding document stale.
- Чтение stale binding document завершается явной ошибкой/диагностикой; сервис не «подлечивает» ссылки автоматически.
- Перед удалением/изменением типа Point выполняется dependency preview. Удаление запрещается, пока зависимые bindings не удалены или не перепривязаны отдельной авторизованной операцией.
- Изменение графа проверяет все затронутые bindings до commit. Нельзя сохранить graph revision, оставив ссылку на отсутствующий block/port.
- Восстановление старого Project/Station snapshot не оживляет старые связи молча: binding revision остаётся отдельной историей и должна пройти повторную проверку и явное восстановление.
- Graphics bindings будут отдельным типизированным ресурсом/частью Graphics Document после появления канонической Rust Graphics модели. Не вводить фиктивные Page/Element ID в текущий FBD binding store.

## API и безопасность (следующий этап)

Команды create/update/delete должны быть доступны только через Rust Engineering API:
- RBAC scope на Project/Application/Station;
- CSRF и same-origin для browser write;
- actor берётся из проверенной сессии, не из request body;
- audit record включает binding ID, Point ID, consumer, before/after revision и результат;
- request содержит все revision preconditions;
- read API возвращает Point backlinks и typed consumer descriptor;
- HTML Workbench не пишет файлы и не обращается к C Workers напрямую.

## Проверки и незакрытые тесты

1. create/load/history round-trip;
2. process restart persistence;
3. concurrent writers: ровно один CAS winner;
4. stale Project/Application/Station/Point revision;
5. unknown Point, block, port and wrong port direction;
6. scalar/unit mismatch and unsupported unit;
7. duplicate binding to one input port;
8. graph edit that removes a bound block/port;
9. Point deletion/type change while referenced;
10. FBD-derived output hidden feedback rejection;
11. immutable revision written but current replace fails;
12. Windows and Linux atomic replacement behavior;
13. corrupt/unknown schema fail-closed;
14. audit actor cannot be supplied by browser.

## Реализационный порядок

1. Add resource types and strict schema codec.
2. Add DurableProjectStore sidecar paths, envelope, read/current/history and CAS save under the existing store lock.
3. Validate complete proposed binding set against one consistent Project + Station snapshot before commit.
4. Add dependency index/read service and deletion guard. Initial `PointDependencyIndex` is now implemented for persisted FBD input bindings and FBD-derived Point owners; it validates referenced block/port existence, direction, Point revision and exact scalar/unit type against the versioned BlockTypeRegistry. It provides reverse lookup by Point and FBD block, plus deletion-preflight guards.
5. Add Rust HTTP API with RBAC/audit.
6. Add HTML Nav/Sync Tree, Search Sidebar multi-link and Point backlinks.

Текущий статус: типы, sidecar current/revision storage, shared OS lock, CAS save и тест положительного round-trip с реальным Station Point + зарегистрированным FBD Input port реализованы в коде. Добавлена проверка, что immutable history остаётся читаемой после продвижения Station revision, хотя текущая binding-конфигурация становится stale и не может загружаться как исполняемая. Чтения sidecar ограничены по размеру даже при конкурентном росте файла. Добавлен конкурентный CAS тест с двумя писателями и проверкой единственного победителя, но его фактический запуск ещё не подтверждён CI. Нет fault-injection для неудачного replace, Windows/Linux acceptance, интеграции dependency guard непосредственно в Project/Station delete/update commits, Graphics/alarm/history/schedule dependency adapters, HTTP API, RBAC/audit и HTML UI. Индекс пока является чистым производным read/preflight компонентом, а не атомарной блокировкой удаления. До закрытия этих пунктов ресурс не считается готовым к промышленной эксплуатации и не доступен инженерному UI.
