# ADR DEV472 — Подписанные артефакты C Worker и Release Registry

- Статус: принято как контракт Этапа 1; реализация CI и Rust Host ещё не выполнена.
- Дата: 2026-12-03.
- Область: BACnet/IP и Modbus TCP C Workers; Windows x86_64 и Linux x86_64.

## Контекст

CI уже собирает и тестирует C Workers на Windows и Linux, но текущие workflow не формируют подписанные неизменяемые релизные артефакты. Rust WorkerRegistry загружается при старте Host и не является механизмом онлайн-ротации. Deployment Manager DEV110 переносит конфигурацию проекта (.avicpkg), а не бинарники Workers. SHA-256 без подписи подтверждает целостность относительно манифеста, но не издателя.

Разделяем Build/Test, Sign, Publish и Engineer Approval. Успешный CI и публикация никогда не означают разрешение на установку.

## 1. Artifact Manifest v1

Каждая комбинация драйвера и платформы публикуется отдельным артефактом. Bundle содержит один исполняемый файл, точный `worker-manifest.json`, detached `worker-manifest.sig`, provenance и тестовые свидетельства.

Обязательные поля manifest:
- `manifest_version`: 1;
- `driver_id`: `bacnet-ip` или `modbus-tcp`;
- `worker_version`: SemVer;
- `platform`: `windows-x86_64` или `linux-x86_64`;
- `artifact_id`: `<driver_id>/<worker_version>/<platform>/sha256:<executable_sha256>`;
- `executable`: basename, размер в байтах, SHA-256;
- `host_compatibility`: min/max Host version (max может быть null);
- `protocol_contract`: версии Worker IPC, Control protocol и config schema;
- `point_binding_schema_version`;
- `build_provenance`: repository, полный Git commit SHA, workflow file и run ID;
- `test_evidence`: успешные CTest и platform-specific Supervisor integration suite identifiers.

Manifest не содержит адресов оборудования, credentials, секретов, Site Profile, ключей и полевых значений. JSON Schema v1 будет храниться рядом с реализацией контракта; неизвестные поля запрещены.

## 2. Подпись и доверие

- Алгоритм: Ed25519.
- Подписываются точные UTF-8 байты `worker-manifest.json`; подпись detached, base64.
- Host проверяет подпись исходных байтов до JSON parsing. Запрещён parse→serialize→verify.
- Signature metadata: `algorithm`, `key_id`, `signature`.
- `key_id` выбирает публичный ключ из локального Host trust store. Ключ, доставленный внутри того же пакета, не является доверенным.
- Production private key не хранится в Git, CI artifacts, workflow YAML или обычных repository secrets. Предпочтителен HSM-backed signing service. Переходный вариант — защищённый GitHub Environment с обязательным reviewer и минимальными правами.
- Тестовый ключ допустим только в тестах и не входит в production trust store.

## 3. Release Registry

Registry индексирует релизы по `artifact_id` и хранит manifest, signature, digest всего bundle, бинарник, provenance/test evidence, commit SHA, workflow run ID, платформу и release channel.

Отдельный release workflow запускается только после успешных обязательных CI jobs. PR CI не публикует production releases и не получает signing credentials. Для GitHub Releases следует включить immutable releases, если эта возможность доступна в репозитории. Если она недоступна, Registry обязан запрещать повторную публикацию того же `artifact_id` с другим содержимым; Host проверяет подпись, executable hash и bundle digest.

## 4. Разделение полномочий

| Действие | Исполнитель | Ограничение |
|---|---|---|
| Build / CTest / Supervisor tests | CI | Не разрешает установку |
| Sign manifest | Защищённый издатель | Не разрешает установку на станцию |
| Publish artifact | Release workflow | Не активирует Worker |
| Approve deployment | Аутентифицированный инженер | Не меняет артефакт |
| Verify / stage / activate | Rust Host + Station Runtime | Не принимает unsigned/unknown artifact |

Engineer Approval будет отдельной аудируемой записью, связанной с `artifact_id`, station identity, текущим и целевым generation, compatibility report, maintenance-window/safe-restart decision, actor и expiry. Approval не помещается в manifest: он относится к конкретной установке, а не к происхождению бинарника.

## 5. Обязательные проверки Rust Host

Fail-closed порядок:
1. Проверить разрешённый `key_id` и подпись точных байтов manifest.
2. Выполнить strict schema validation; неизвестные поля запрещены.
3. Сверить driver_id, platform/ABI, размер и SHA-256 исполняемого файла.
4. Пересчитать и сверить artifact_id.
5. Проверить IPC/control protocol, config schema, point-binding schema и Host version compatibility.
6. Проверить provenance, обязательные test evidence и release channel.
7. До активации проверить отдельное действующее Engineer Approval.

SHA-256 без подписи не доказывает издателя. IPC caller не может задавать executable path, hash, registry entry или signing key.

## 6. Что не реализовано этим ADR

Документ фиксирует решение, но не заявляет реализованными release workflow, production signer, Registry client/trust store в Rust, динамическую перезагрузку WorkerRegistry, StageWorkerUpdate/ActivateWorkerGeneration, Engineer Approval API/UI, side-by-side activation, socket handover, rollback или durable telemetry spool.

До завершения этих реализаций нельзя называть обновление горячим или бесшовным. Текущая процедура обновления остаётся обслуживаемой и может требовать остановки Host.

## 7. Критерии приёмки Этапа 1

- BACnet/IP и Modbus TCP публикуются раздельно для каждой поддерживаемой платформы.
- Bundle содержит manifest, подпись, provenance и тестовые свидетельства.
- Изменение любого байта manifest, подписи или бинарника приводит к отказу проверки.
- Подмена driver_id, platform, executable hash, IPC version или config schema приводит к отказу.
- Unknown key_id, unsigned artifact и неподдерживаемая платформа отклоняются.
- PR CI не имеет production signing key и не публикует production release.
- Повторная публикация artifact_id с другим содержимым запрещена.
- Windows и Linux подтверждены реальными CI workflow runs.

## Следующие этапы

1. Реализовать release workflow, signing integration и Registry publication.
2. Реализовать Rust Host Artifact Admission API и локальный trust store.
3. Реализовать Engineer Approval + Compatibility Gate, привязанные к immutable artifact_id и station/generation.
4. Реализовать phased handover: stage → prepare → stop old → OS process reap → start new → свежая телеметрия/health check → commit; bounded rollback.
5. Отдельно определить политику качества/пропусков телеметрии в окне переключения.
