# DEV348F — Immutable Point Class Registry and Manifest Binding

Дата: 01.12.2026  
Статус: Draft implementation foundation  
База: DEV348E / PR #91

## 1. Назначение

DEV348F добавляет immutable Rust registry для Point Class descriptors и point bindings, полученных из Station Manifest.

Критически важно: этот модуль **не проверяет подпись Manifest** и не разбирает Deployment Package. Его вход обязан быть подготовлен вызывающим слоем только после проверки подписи, digest, Artifact ID, ABI/compatibility и Generation. API называется `load_after_manifest_verification`, чтобы подчеркнуть обязательную precondition.

## 2. Модель каталога

`StationManifestPointClassCatalog` содержит:
- Manifest Generation;
- набор versioned `PointClassDescriptor`;
- набор `ManifestPointClassBinding` с point ID, registered source ID, class ID и class version.

Ключ класса — пара `(class_id, class_version)`; разные immutable versions одного class ID могут сосуществовать. Точная версия binding должна существовать. Неизвестная версия не заменяется latest/default.

Ключ binding — point ID. На одну точку разрешена ровно одна binding в активном Manifest Generation.

## 3. Разрешение Worker sample

`PointClassRegistry::resolve_sample` выполняет:
1. WorkerSampleV2 schema/identity/sequence/timestamp metadata validation.
2. Проверку Generation против активного Registry Generation.
3. Поиск point ID в trusted Manifest bindings.
4. Сверку registered source ID с source ID из authenticated Worker envelope.
5. Разрешение точного class ID + version.
6. Возврат immutable descriptor reference.

WorkerSampleV2 не содержит class ID, class version или delivery policy. Следовательно Worker не может переопределить инженерную политику в telemetry payload.

## 4. Fail-closed правила

Registry отвергает:
- Generation 0;
- invalid Point Class descriptor;
- duplicate class ID + version;
- duplicate point binding;
- invalid point/source identity;
- binding на неизвестный class/version;
- sample с неизвестным point ID;
- source mismatch;
- stale/future Generation;
- invalid WorkerSample schema/sequence/timestamp metadata.

Нет fallback на default class, latest version или guessed binding.

## 5. Lifecycle и ownership

- HTML/JavaScript Workbench редактирует Point Class descriptors и bindings через Rust Engineering Core; только Rust Core валидирует и формирует Station Manifest.
- Deployment/Manifest verification layer проверяет подпись, digest, Artifact ID и Generation до вызова Registry loader.
- Rust Station Runtime владеет активным Registry и использует его для каждого sample.
- Registry immutable в рамках Generation. Изменение binding/class требует нового валидированного Artifact/Generation и атомарной активации.
- Rust Supervisor не владеет Point Class Registry; C Worker не владеет Point Class policy.

## 6. Ограничения DEV348F

Реализован только registry primitive и его unit tests. Не реализованы:
- криптографическая проверка Manifest signature;
- Deployment Package parser / Manifest loader;
- Artifact ID, ABI, digest verification;
- runtime activation/swap/rollback registry при Stage/Activate/Commit;
- интеграция registry в существующий Worker ingress / Point Runtime publish path;
- persistence/recovery of active registry;
- PointValue v2 wire codec и production Quality/Freshness Engine.

Не считать Registry production-ready до подключения к реальному signed Manifest loader и атомарному Generation deployment flow.
