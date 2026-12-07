# Rust Engineering Tree — Live Runtime Overlay v1

Статус: **SPECIFIED / IMPLEMENTED; TESTED ожидает exact-HEAD CI; ACCEPTED — нет**.

## Разделение модели

Engineering Tree содержит каноническую конфигурационную топологию Project/Application/Station/Network/Driver/Device/Point. Он не хранит live value, quality, freshness, sequence или Runtime state.

Live Runtime Overlay — отдельное read-only представление. Оно соединяет канонический Point ID из сохранённой Station-конфигурации с согласованным snapshot из Station Runtime. Значения не копируются обратно в Project/Station Store.

## Endpoint

`GET /api/v1/projects/{project_id}/applications/{application_id}/stations/{station_id}/runtime/points`

Условия доступа:

- доверенная HTTP middleware должна установить `EngineeringPrincipal`;
- обязательны `engineering.tree.read` и `engineering.runtime.read`;
- principal должен иметь доступ к указанному Project;
- клиент не передаёт произвольный список Point IDs;
- Point IDs извлекаются из точного persisted Project/Application/Station snapshot;
- Runtime client регистрируется доверенным composition root через lifecycle-managed `RuntimeStationRegistry` по ключу Project/Application/Station. Регистрация после старта owner; unregister до его остановки или замены. Дубликат ключа отклоняется; registry ограничен 4096 зарегистрированными Station.

## Snapshot consistency

1. API читает Station Point catalog вместе с Application revision и Station revision.
2. По этим Point IDs запрашивает bounded snapshot у `StationRuntimeControlClient::point_snapshot_page`.
3. Проверяет Station ID, deployment identity (если она присутствует) и соответствие Generation каждого Point общему snapshot Generation.
4. Повторно читает Station catalog. Если Application или Station revision изменились, возвращает conflict вместо смешивания конфигурационных поколений.
5. Возвращает конфигурационные revisions отдельно от Runtime Generation. Эти номера не взаимозаменяемы.

Ответ содержит Point ID, value, quality, source/receive/server timestamps, source ID, Runtime Generation, sequence, status flags и schema version. Отсутствующее значение остаётся `null`; API не синтезирует Good quality и не подменяет отсутствующую телеметрию.

## Границы ответственности

- C Workers выполняют только протокольный I/O.
- Worker Data Plane остаётся единственным путём admission телеметрии.
- Station Runtime остаётся владельцем Point/Signal values и их quality.
- Supervisor не проксирует telemetry и не является источником live значения для дерева.
- Engineering Tree API только читает конфигурацию и запрашивает Runtime snapshot.
- HTML5/JavaScript отвечает за отображение overlay; API не вводит Python execution path.

## Ограничения v1

- Pull snapshot, не WebSocket/SSE subscription.
- Не более 4096 Point IDs за один запрос; paging большого Station должен быть добавлен отдельно.
- `RegisteredStationRuntimeNode` даёт lifecycle-safe composition primitive, но ещё не подключён к реальному Supervisor/Host Station activation/deactivation coordinator. Автоматическая регистрация из Supervisor пока не реализована. Для зарегистрированных Node API фиксирует ожидаемый Deployment Generation и отклоняет snapshot от другого поколения; legacy map-router остаётся без generation fence и предназначен только для совместимости/тестов.
- Нет браузерного Workbench consumer и browser E2E.
- Отсутствующий Runtime client или недоступный owner возвращает unavailable; несовпадение revisions — conflict.
- Windows/Linux exact-head CI обязателен до acceptance.

## Acceptance

- [ ] Linux/Windows API, Core и Runtime CI зелёные на одном HEAD.
- [ ] Авторизация: отсутствие runtime scope и отсутствие project grant отклоняются.
- [ ] Snapshot: чужой Station, несовпадающий Generation и config revision race отклоняются.
- [ ] Null/Bad/Uncertain/CommLost quality передаются без улучшения качества.
- [ ] HTML5 Workbench отображает конфигурационное дерево и live overlay как разные слои.
