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
