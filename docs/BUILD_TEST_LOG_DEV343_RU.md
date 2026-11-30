# DEV343 — журнал Station Manifest & Capabilities

Дата: 2026-11-30  
Тип работы: аудит существующих Station/Transfer/Runtime моделей и спецификация Manifest/Capabilities. Код исполнения не менялся.

## Аудит main

Проверены:
- `avic_core/domain/models.py`: Station содержит project_id/config_revision; есть доменные Component, Link, Point, Device, DriverInstance и связанные модели.
- `avic_core/transfer/station.py`: StationTransferManager использует AVIC_STATION_PACKAGE format v1, avic-station.json и payload/station.json; transfer package исключает runtime history/secrets и import оставляет activation NOT_ACTIVATED.
- `avic_core/runtime/manager.py`: RuntimeManager управляет lifecycle state/generation и hook calls; не исполняет Station application и не валидирует target capabilities.
- `avic_core/api/public.py`: StationRuntimeView — lifecycle projection, не runtime manifest.
- `avic_core/ui/project_station.py`: Project/Station CRUD и optimistic versioning.

## Выявленные коллизии / решения

1. Нельзя переиспользовать Station Transfer v1 как executable deployment manifest: назначение и trust/lifecycle разные.
2. RuntimeManager не должен превращаться в FBD scheduler; он является lifecycle facade/control-plane projection до подключения Rust Runtime Host.
3. Domain Station не следует перегружать hardware-specific полями. Host profile/capabilities принадлежат отдельным runtime contracts.
4. Driver protocol acquisition отделён от authoritative Station point values/quality. Целевой Point/Signal Runtime owner — Rust Station Runtime согласно DEV342; DEV340-A Python ownership считается superseded для target architecture.
5. Manifest описывает требования и bindings, но не хранит секреты, site credentials или фактические runtime values.
6. Один Station package не считается совместимым с любым устройством автоматически: обязательна capability validation и fail-closed deployment.

## Изменения

- Добавлен `docs/architecture/AVIC_STATION_MANIFEST_CAPABILITIES_DEV343_RU.md`.
- Добавлен этот журнал.

## Проверки и ограничения

Это документальная спецификация по исходникам GitHub main. Локальные тесты и runtime CI не запускались. Не реализованы JSON Schema, Manifest parser, Host capability provider, compatibility validator, signing, deployment activation/rollback или Rust Station Runtime.

## Следующий этап

DEV344 — FBD Semantic Contract: typed ports, block IDs/versions, execution/state semantics, quality propagation, deterministic test vectors и compatibility rules. Manifest будет ссылаться на этот каталог блоков, а не дублировать его.


## Явная маркировка старых реализаций (DEV343 amendment)

По просьбе владельца проекта добавлена обязательная пометка, чтобы будущие этапы разработки не приняли текущий Python-код за целевую архитектуру.

Добавлен реестр `docs/architecture/LEGACY_IMPLEMENTATION_REGISTER_RU.md` с правилами LEGACY / TRANSITIONAL — NOT TARGET и CURRENT — LIMITED SCOPE.

В существующие исходники добавлены module-level предупреждения:
- `avic_core/runtime/fbd_execution.py`: Python FBDExecutionService — только временная инженерная симуляция/диагностика/test oracle; не production Station Runtime; не расширять для управления оборудованием.
- `avic_core/points/runtime.py`: Python PointRuntimeService — временная текущая реализация; не целевой владелец production values/quality/snapshots; не допускать двух publishers на одну точку.
- `avic_core/runtime/manager.py`: RuntimeManager — только ограниченный lifecycle/control-plane facade; не FBD engine и не process supervisor.

Отдельно зафиксировано, что:
- `DriverManagerService` остаётся действующим ограниченным engineering catalog/inventory; в него нельзя добавлять запуск процессов, polling или restart loops.
- `StationTransferManager` остаётся Engineering Transfer Package v1; он не является Deployment Package и не активирует Station.

Изменения сделаны как явные docstring/документационные маркеры, без изменения алгоритмов выполнения или поведения API. Это не отключает legacy paths автоматически и не доказывает Rust parity.

### Проверка
- Проверены точные исходники трёх помеченных Python-модулей и их текущие SHA перед изменением.
- Изменены три module docstrings и добавлен централизованный реестр.
- Runtime tests не запускались в GitHub; локальное выполнение не заявляется.
- Перед merge обязателен CI, включая импорт/compile checks: module docstrings расположены перед `from __future__ import annotations`, чтобы сохранить правила Python future imports.


## DEV343 amendment — legacy driver implementations and C Worker policy

По уточнению владельца проекта зафиксировано общее правило: все AVIC protocol drivers, кроме KNX, являются C Worker implementations. KNX/XKNX — единственное исключение.

По аудиту DEV340-A фактическая текущая схема такова:
- BACnet/IP, Modbus TCP/RTU и MQTT имеют C Worker реализации.
- Python NativeDriverWorker пока запускает C процессы и владеет pipes/readers/shutdown.
- Modbus, BACnet и MQTT adapters содержат собственные recovery/restart механизмы; их необходимо передать Rust Supervisor, иначе возникнет двойной Recovery Policy Engine.
- KNX использует отдельную Python/XKNX интеграцию и исключён из C migration.

Обновлено:
- `LEGACY_IMPLEMENTATION_REGISTER_RU.md`: добавлены target matrix, transitional markers, сохранение worker granularity и acceptance gate.
- `avic_core/drivers/manager.py`: добавлена module-level граница DriverManagerService — engineering catalog/inventory only.
- `avic_core/drivers/catalog.py`: добавлено правило C Workers except KNX; Python protocol fallbacks запрещены.

Важно: изменения только документируют ownership и не отключают существующие драйверы/процессы. Rust process ownership migration не выполнена. Тесты/CI для этого amendment ещё не запускались; требуется CI перед merge.
