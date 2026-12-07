# Инвентаризация API Workbench для миграции на Rust

**Источник:** `AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/avic_core/ui/app.py`, ветка `feat/rust-station-acquisition-scheduler-v1`, blob `267ec60f53f9c9990bfb99268fe7397ab4b1233d`.

В файле найдено **175 route declarations**. Это инвентаризация деклараций FastAPI, не полная спецификация поведения. Путь, метод и строка приведены для трассируемости; request/response schemas, ошибки, permissions, audit events, service ownership и побочные эффекты ещё требуется извлечь.

## Правила миграции

1. Не переносить маршруты как Python proxy и не запускать Python subprocess из Rust.
2. Для каждого маршрута зафиксировать request/response schema, ошибки, permissions, audit events, ownership, generation/lease checks и побочные эффекты.
3. Read-only API переносить отдельно от mutations. Mutations — только через Rust domain services; команды — исключительно через Rust Command Engine.
4. Discovery остаётся observation/candidate до явного подтверждения import; производитель/модель/instance не угадываются.
5. FBD compile/runtime API не должен исполняться в HTTP task; HTTP вызывает bounded Core/Runtime command interface.
6. Station transfer сохраняет Artifact ID/Generation и stage/validate/activate/rollback transaction.
7. FastAPI route удаляется только после parity tests, UI cutover и regression coverage на Windows.

## Текущая граница Rust Host

Rust Host обслуживает статические HTML/JS, health и закрытую API boundary. Default session verifier — deny-all. Engineering API routes ещё не реализованы в Rust; после прохождения тестового/подключённого verifier возвращается NOT_IMPLEMENTED. Эта инвентаризация не означает готовность маршрутов.

### Workbench pages, web pages and graphics
- `GET /avic-static/save-manager.js` (app.py:665)
- `GET /avic-static/application-lifecycle.js` (app.py:671)
- `GET /` (app.py:677)
- `GET /pages` (app.py:681)
- `GET /repository` (app.py:686)
- `GET /logic` (app.py:693)
- `GET /graphics` (app.py:697)
- `GET /api/stations/{station_id}/web-pages` (app.py:701)
- `POST /api/web-pages` (app.py:707)
- `GET /api/web-pages/{node_id}` (app.py:714)
- `GET /api/stations/{station_id}/repository-assets` (app.py:720)
- `POST /api/stations/{station_id}/repository-assets` (app.py:726)
- `GET /api/repository-assets/{asset_id}` (app.py:738)
- `POST /api/web-pages/{node_id}/publish` (app.py:757)
- `POST /api/web-pages/{node_id}/unpublish` (app.py:764)
- `POST /api/web-pages/{node_id}/rollback` (app.py:771)
- `GET /published/{station_id}/{page_path:path}` (app.py:778)
- `GET /published-graphics/{station_id}/{document_id}` (app.py:836)
- `GET /published-graphics/{station_id}/{document_id}/bindings` (app.py:919)
- `PUT /api/web-pages/{node_id}` (app.py:960)
- `POST /api/web-pages/{node_id}/move` (app.py:967)
- `POST /api/web-pages/{node_id}/reorder` (app.py:974)
- `DELETE /api/web-pages/{node_id}` (app.py:981)
- `POST /api/web-pages/{node_id}/graphics` (app.py:988)
- `DELETE /api/web-pages/{node_id}/graphics/{graphic_id}` (app.py:995)
- `GET /api/graphics/library` (app.py:1029)
- `GET /api/graphics/custom-symbols/{symbol_id}/svg` (app.py:1081)
- `GET /api/graphics/library/{symbol_id}/svg` (app.py:1123)
- `GET /api/graphics/{document_id}/bindings/evaluate` (app.py:1141)
- `GET /api/graphics/{document_id}/logic-bindings/evaluate` (app.py:1146)
- `GET /api/graphics/{document_id}` (app.py:1199)
- `GET /api/stations/{station_id}/graphics-points` (app.py:1204)
- `PUT /api/graphics/{document_id}` (app.py:1210)

### Engineering drafts and FBD authoring
- `GET /api/stations/{station_id}/engineering-drafts` (app.py:1151)
- `GET /api/engineering-drafts/{editor}/{station_id}/{resource_id}` (app.py:1159)
- `PUT /api/engineering-drafts/{editor}/{station_id}/{resource_id}` (app.py:1169)
- `DELETE /api/engineering-drafts/{editor}/{station_id}/{resource_id}` (app.py:1184)
- `GET /api/drivers/catalog` (app.py:1221)
- `GET /api/stations/{station_id}/drivers` (app.py:1225)
- `POST /api/stations/{station_id}/drivers` (app.py:1231)
- `GET /api/driver-instances/{instance_id}` (app.py:1238)
- `PUT /api/driver-instances/{instance_id}/config` (app.py:1244)
- `POST /api/driver-instances/{instance_id}/start` (app.py:1263)
- `POST /api/driver-instances/{instance_id}/stop` (app.py:1276)
- `GET /api/driver-instances/{instance_id}/diagnostics` (app.py:1289)
- `GET /api/stations/{station_id}/engineering-workflow` (app.py:1296)
- `GET /api/stations/{station_id}/fbd-studio` (app.py:1305)
- `POST /api/stations/{station_id}/fbd-studio` (app.py:1311)
- `DELETE /api/fbd-studio/{document_id}` (app.py:1318)
- `GET /api/fbd-studio/{document_id}` (app.py:1329)
- `POST /api/fbd-studio/{document_id}/compile-preview` (app.py:1334)
- `POST /api/fbd-studio/{document_id}/compile` (app.py:1345)
- `PUT /api/fbd-studio/{document_id}` (app.py:1356)
- `GET /api/fbd/library` (app.py:1365)
- `GET /api/stations/{station_id}/fbd` (app.py:1369)
- `POST /api/stations/{station_id}/fbd` (app.py:1375)
- `POST /api/stations/{station_id}/fbd/fan-demo` (app.py:1382)
- `GET /api/fbd/{document_id}` (app.py:1389)
- `PUT /api/fbd/{document_id}` (app.py:1394)
- `POST /api/fbd/{document_id}/points/{point_id}` (app.py:1401)
- `POST /api/fbd/{document_id}/pages` (app.py:1412)
- `PATCH /api/fbd/{document_id}/pages/{page_id}` (app.py:1419)
- `DELETE /api/fbd/{document_id}/pages/{page_id}` (app.py:1426)
- `POST /api/fbd/{document_id}/connectives` (app.py:1433)
- `DELETE /api/fbd/{document_id}/connectives/{connective_id}` (app.py:1440)
- `POST /api/fbd/{document_id}/simulate` (app.py:1447)
- `POST /api/fbd-runtime/{document_id}/start` (app.py:1453)
- `POST /api/fbd-runtime/{document_id}/stop` (app.py:1461)
- `GET /api/fbd-runtime/{document_id}/status` (app.py:1467)
- `POST /api/fbd-runtime/{document_id}/tick` (app.py:1471)
- `POST /api/fbd/graphics-bindings` (app.py:1477)

### Schedules and calendar
- `GET /api/stations/{station_id}/schedules` (app.py:1484)
- `POST /api/schedules` (app.py:1494)
- `POST /api/schedules/{schedule_id}/weekly-events` (app.py:1511)
- `POST /api/schedules/{schedule_id}/weekly-days/copy` (app.py:1523)
- `DELETE /api/schedules/{schedule_id}/weekly-events/{event_id}` (app.py:1536)
- `POST /api/schedules/{schedule_id}/special-events` (app.py:1546)
- `DELETE /api/schedules/{schedule_id}/special-events/{event_id}` (app.py:1558)
- `GET /api/schedules/{schedule_id}/evaluate` (app.py:1568)
- `GET /api/stations/{station_id}/schedule-points` (app.py:1577)
- `POST /api/schedules/{schedule_id}/points/{point_id}` (app.py:1589)
- `DELETE /api/schedules/{schedule_id}/points/{point_id}` (app.py:1599)
- `POST /api/schedules/{schedule_id}/override` (app.py:1607)
- `DELETE /api/schedules/{schedule_id}/override` (app.py:1617)

### Projects, station model and licensing
- `GET /api/projects/tree` (app.py:1626)
- `GET /api/engineering/tree` (app.py:1630)
- `GET /api/licensing/status` (app.py:1635)
- `GET /api/licensing/point-usage` (app.py:1662)
- `POST /api/projects` (app.py:1683)
- `POST /api/stations` (app.py:1691)
- `GET /api/engineering/objects/{entity_id}/delete-preview` (app.py:1701)
- `DELETE /api/engineering/objects/{entity_id}` (app.py:1710)
- `PATCH /api/projects/{entity_id}` (app.py:1727)
- `PATCH /api/stations/{entity_id}` (app.py:1728)
- `GET /api/engineering/entities/{entity_id}` (app.py:1950)
- `DELETE /api/engineering/entities/{entity_id}` (app.py:1981)

### Networks, discovery and devices
- `POST /api/engineering/devices/{device_id}/read-values` (app.py:1674)
- `POST /api/stations/{station_id}/networks` (app.py:1741)
- `POST /api/network/{network_id}/channels` (app.py:1789)
- `GET /api/network/interfaces` (app.py:1816)
- `GET /api/network/{network_id}/deployment-check` (app.py:1824)
- `POST /api/network/ping` (app.py:1844)
- `POST /api/network/bacnet/discover` (app.py:1853)
- `GET /api/network/discovery-sessions` (app.py:1862)
- `GET /api/network/discovery-sessions/{session_id}` (app.py:1869)
- `POST /api/network/bacnet/inspect` (app.py:1876)
- `POST /api/stations/{station_id}/devices/import-preview` (app.py:1885)
- `POST /api/projects/stations/devices/import` (app.py:1900)
- `POST /api/stations/{station_id}/protocol-devices/import-preview` (app.py:1909)
- `POST /api/stations/{station_id}/protocol-devices/import` (app.py:1925)
- `GET /api/stations/{station_id}/device-tree` (app.py:1941)
- `POST /api/network/modbus/read` (app.py:2030)
- `POST /api/network/modbus/identify` (app.py:2052)

### Commands, access leases and point runtime
- `POST /api/stations/{station_id}/control/access-lease` (app.py:2073)
- `DELETE /api/control/access-lease/{lease_id}` (app.py:2081)
- `POST /api/stations/{station_id}/control/commands` (app.py:2089)
- `GET /api/stations/{station_id}/control/commands` (app.py:2101)
- `GET /api/control/commands/{command_id}` (app.py:2109)
- `POST /api/control/commands/{command_id}/simulated-feedback` (app.py:2117)
- `GET /api/engineering/points/runtime` (app.py:2125)
- `GET /api/points/{point_id}/runtime` (app.py:2134)
- `GET /api/engineering/points` (app.py:2143)
- `POST /api/engineering/points/{point_id}/favorite` (app.py:2163)
- `DELETE /api/engineering/points/{point_id}/favorite` (app.py:2175)
- `GET /api/engineering/points/export.csv` (app.py:2180)

### Alarms, events and history
- `GET /api/alarms` (app.py:2204)
- `POST /api/alarms` (app.py:2211)
- `POST /api/alarms/{alarm_id}/acknowledge` (app.py:2220)
- `POST /api/alarms/{alarm_id}/return-to-normal` (app.py:2230)
- `GET /api/alarms/{alarm_id}` (app.py:2240)
- `GET /api/alarms/{alarm_id}/notes` (app.py:2245)
- `POST /api/alarms/{alarm_id}/notes` (app.py:2250)
- `GET /api/alarm-history` (app.py:2257)
- `GET /api/events` (app.py:2262)
- `POST /api/events` (app.py:2267)
- `GET /api/stations/{station_id}/history/points` (app.py:2276)
- `PUT /api/stations/{station_id}/history/points/{point_id}` (app.py:2285)
- `POST /api/history/samples` (app.py:2303)
- `GET /api/stations/{station_id}/points/{point_id}/history/rollup` (app.py:2319)

### Dependencies, notifications and analytics
- `POST /api/dependencies` (app.py:2324)
- `GET /api/engineering/objects/{object_id}/dependencies` (app.py:2333)
- `GET /api/engineering/objects/{object_id}/cleanup-preview` (app.py:2337)
- `POST /api/notifications/routes` (app.py:2341)
- `GET /api/notifications/routes` (app.py:2350)
- `POST /api/notifications/outbox` (app.py:2353)
- `GET /api/notifications/outbox` (app.py:2360)
- `POST /api/analytics/tags` (app.py:2365)
- `GET /api/analytics/tags/{tag}` (app.py:2374)
- `POST /api/analytics/aggregate` (app.py:2378)

### Time, transfer, platform and lifecycle
- `GET /api/core/shutdown-preview` (app.py:468)
- `POST /api/core/shutdown` (app.py:476)
- `GET /api/platform/catalog` (app.py:2194)
- `GET /api/platform/catalog/{module_id}` (app.py:2198)
- `PUT /api/stations/{station_id}/time` (app.py:2384)
- `GET /api/stations/{station_id}/time` (app.py:2393)
- `PUT /api/stations/{station_id}/devices/{device_id}/time-sync-permission` (app.py:2396)
- `GET /api/stations/{station_id}/devices/{device_id}/time-sync-permission` (app.py:2405)
- `GET /station-transfer` (app.py:2408)
- `GET /api/station-transfer/catalog` (app.py:2412)
- `POST /api/station-transfer/export` (app.py:2427)
- `POST /api/station-transfer/inspect` (app.py:2460)
- `POST /api/station-transfer/stage` (app.py:2515)
- `POST /api/station-transfer/commit` (app.py:2536)
- `GET /api/platform/status` (app.py:2573)
- `GET /api/ui/manifest` (app.py:2590)
- `GET /api/ui/health` (app.py:2653)

### Не распределённые маршруты (нужна ручная классификация)
- `GET /api/stations/{station_id}/graphics` (app.py:1002)
- `POST /api/stations/{station_id}/graphics` (app.py:1008)
- `POST /api/stations/{station_id}/graphics/fan-demo` (app.py:1015)
- `POST /api/stations/{station_id}/graphics/ahu-demo` (app.py:1022)
- `GET /api/stations/{station_id}/graphics/symbols` (app.py:1035)
- `GET /api/stations/{station_id}/graphics/svg-assets` (app.py:1046)
- `POST /api/stations/{station_id}/graphics/svg-assets` (app.py:1059)
- `DELETE /api/stations/{station_id}/graphics/svg-assets/{symbol_id}` (app.py:1093)
- `GET /api/stations/{station_id}/points/{point_id}/history` (app.py:2312)

## Статус

- **INVENTORIED:** 175 route declarations.
- **IMPLEMENTED in Rust:** health/static host and fail-closed session/permission/CSRF middleware only.
- **NOT IMPLEMENTED:** production session store/login, audit persistence, role mapping, domain API parity, Project/Station Store integration, driver/FBD/schedule/alarm/history/transfer routes.
- **NOT ACCEPTED:** FastAPI removal and Python-free Workbench release.
- **Unclassified:** 9 route declarations (must be zero before route-by-route migration sign-off).
