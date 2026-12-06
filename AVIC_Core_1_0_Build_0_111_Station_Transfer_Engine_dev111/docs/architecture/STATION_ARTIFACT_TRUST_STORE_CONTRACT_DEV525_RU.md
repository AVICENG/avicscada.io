# DEV525 — Контракт доверенного Station Artifact Trust Store

**Статус:** нормативная спецификация. Сам документ не означает, что resolver, trust store или provisioning уже реализованы либо протестированы.

## 1. Граница доверия

Host Control IPC принимает только scope identifiers, `manifest_id` и ожидаемый `manifest_sha256`. Запрос не может передавать путь, байты манифеста, подпись, публичный ключ, executable path или point bindings. Пути и service identity задаются локальной конфигурацией службы. Публичные ключи поступают только из service-pinned `trust_root`; Station Artifact не может добавлять ключи.

SHA-256 запроса и Ed25519 — независимые обязательные проверки: SHA-256 связывает запрос с точными байтами manifest, Ed25519 удостоверяет издателя. Подписываются точные исходные байты `manifest.json`, без JSON canonicalization. Подпись проверяется до JSON parsing.

## 2. Layout

```text
<service-state>/
  trust_root/
    trust-store.json
    keys/<key_id>.pub
  station-artifacts/
    <installation_id>/<project_id>/<station_id>/<manifest_id>/
      manifest.json
      manifest.sig
```

- `trust_root` и `station-artifacts` — service-owned roots, не IPC-параметры.
- Public key: Ed25519 raw key, 32 bytes, lowercase hex.
- Detached signature: 64 bytes, lowercase hex в UTF-8 файле.
- `trust-store.json` имеет строгую схему и явный allowlist key IDs. Никакого автоматического импорта ключей из пакета.
- Идентификаторы — ASCII tokens `[A-Za-z0-9._-]`; запрещены пустые, `.`, `..`, любая последовательность `..`, slash/backslash, NUL, control и non-ASCII. Каждый ID — ровно один path component.

## 3. Защита файловой границы

### Unix
- Root и каждый промежуточный каталог проверяются по открытому FD через `fstat`: directory, ожидаемый service UID, запрет group/other write (`mode & 0o022 == 0`).
- Пошаговый обход через `openat(dir_fd, component, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)`; файлы открывать относительно проверенного directory FD с `O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK`.
- Проверять owner/mode/type каждого открытого объекта. Не использовать `canonicalize()` + обычный `read(path)` как TOCTOU-защиту.

### Windows
- Каждый компонент открывается handle-based с `FILE_FLAG_OPEN_REPARSE_POINT`; проверять reparse tag по открытому handle и отклонять reparse points.
- Проверять владельца и DACL относительно service SID; запретить запись неавторизованным субъектам.
- Если реализация не может подтвердить reparse/DACL безопасность по handle, она обязана fail closed; path-based fallback запрещён.

### Bounded read
- `MAX_STATION_MANIFEST_BYTES = 1 MiB`; signature/key имеют отдельные малые точные лимиты.
- Размер проверяется по уже открытому handle до чтения: Unix `fstat`, Windows `GetFileInformationByHandle`.
- Принимать только regular file с размером в допустимом диапазоне. Читать не более лимита + 1 и проверять фактический размер; не использовать неограниченный `read_to_end`. Аналогичные ограничения применяются к trust-store и signature.

## 4. Порядок resolver

1. Валидировать `installation_id`, `project_id`, `station_id`, `manifest_id`.
2. Проверить service-owned roots, права и владельца; безопасно открыть каждый сегмент пути без следования по symlink/reparse point.
3. Открыть manifest, signature и pinned key по handle/FD; проверить тип, владельца, права и bounded size.
4. Вычислить SHA-256 сырых manifest bytes и сравнить с lowercase 64-hex digest из запроса.
5. Проверить key ID по локальному allowlist; проверить Ed25519 над сырыми manifest bytes. Любая ошибка — отказ.
6. Только после подписи разобрать JSON со строгой схемой и запретом неизвестных полей.
7. Сверить scope: installation/project/station/driver_instance, profile_id, protocol, artifact_generation с PreparedWorkerInstance и доверенным WorkerProfile.
8. Проверить bindings: 1..=4096 записей; допустимые непустые point IDs, уникальные point IDs и уникальные адресные кортежи.
9. Вернуть `ResolvedPointManifest`, сформированный только из проверенных полей. Не возвращать произвольные поля или файловые пути.

## 5. Station Manifest v1

Корневой объект имеет `additionalProperties: false` и содержит:
- `manifest_version = 1`;
- `installation_id`, `project_id`, `station_id`, `driver_instance_id`;
- `profile_id`;
- `protocol`: `modbus-tcp`, `modbus-rtu` или `bacnet-ip`;
- `artifact_generation`: unsigned integer > 0;
- `source_id`: непустая bounded string;
- `point_bindings`: 1..=4096 типизированных binding objects;
- для `modbus-rtu` обязателен `serial_config`; для остальных протоколов это поле запрещено.

Modbus TCP binding: ровно `unit_id` (0..=247), `function` (1..=4), `address` (0..=65535), `point_id`. Modbus RTU использует тот же tuple, но `unit_id` строго 1..=247; broadcast Unit ID 0 запрещён. Ключ уникальности адреса: `(unit_id, function, address)`. Если binding описывает диапазон регистров, запрещать пересечение диапазонов одного unit/function, а не только совпадение начального адреса.

Подписанный `serial_config` для Modbus RTU содержит строго: `endpoint`, `baud_rate`, `parity`, `data_bits`, `stop_bits`, `rts_mode`, `timeout`. Endpoint — bounded non-empty string без control characters; baud rate — 1200/2400/4800/9600/19200/38400/57600/115200; parity — N/E/O; data bits — 5..8; stop bits — 1 или 2; RTS — none/up/down; timeout — 0.1..10 секунд. Неизвестные поля запрещены. Rust Host Control копирует эти значения в Worker configure только после проверки подписи; конфликт с неподписанным `worker_config` приводит к отказу. Адрес endpoint для SerialLease берётся исключительно из этого подписанного объекта. Допустимый Unit ID allowlist формируется из подписанных `point_bindings`, а не из caller config.

BACnet/IP binding: `object_type`, `object_instance`, `property_id`, optional `array_index`, `point_id`. `device_instance` задаётся один раз на уровне Worker instance config (root configure field), как уже требует BACnet C Worker; его значение входит в scope/profile validation и не дублируется в каждой binding-записи. Ключ уникальности внутри одного Worker instance: `(object_type, object_instance, property_id, array_index)`. Нормализация отсутствующего `array_index` — `UINT32_MAX`, ровно как в C publisher и Rust Host validator. Если в будущем один Worker instance будет обслуживать несколько BACnet devices, это потребует отдельной версии схемы с явным device_instance в binding и одновременного изменения C publisher, Rust validator и Station Manifest.

Protocol tuple и диапазоны проверяются по тем же типам/диапазонам, что C Worker decoder/publisher. Несовпадение protocol с trusted WorkerProfile или prepared expected identity запрещает provisioning до создания endpoint или Runtime lane.

Worker executable digest, platform, ABI, IPC/control/config schema, build provenance, CI evidence и release channel относятся к подписанному Worker Release Manifest и production Admission Authority по ADR DEV472. Station point manifest не заменяет эти доказательства.

## 6. Fail-closed errors

Внутренние коды: `invalid_artifact_identifier`, `artifact_root_insecure`, `trust_root_insecure`, `symlink_rejected`, `reparse_point_rejected`, `manifest_not_found`, `manifest_too_large`, `unknown_signing_key`, `unsigned_manifest_rejected`, `signature_verification_failed`, `manifest_sha256_mismatch`, `manifest_schema_invalid`, `manifest_scope_mismatch`, `manifest_profile_mismatch`, `manifest_protocol_mismatch`, `manifest_generation_mismatch`, `empty_point_bindings`, `duplicate_point_id`, `duplicate_protocol_binding`, `overlapping_register_range`.

На Host Control wire boundary ошибки могут отображаться обобщённо как `driver_instance_manifest_rejected`; детальная причина — в локальном защищённом audit log без секретов.

## 7. Rust implementation contract

- Module: `station_artifact_resolver.rs`, экспорт из `lib.rs`.
- Resolver config содержит только service-owned roots, service identity и pinned trust policy.
- Ed25519 — проверенная библиотека (например, `ed25519-dalek`), без самописной криптографии.
- Unix: FD-relative path walk и `O_NOFOLLOW`; Windows: handle/reparse/DACL checks.
- Нет permissive fallback на неподдерживаемой платформе.
- Нет `test_complete_evidence`, тестовых ключей, caller-supplied paths или caller-supplied public keys в production конструкторах.

## 8. Required fault-injection tests

- Traversal во всех ID: `..`, `a/../b`, backslash traversal, absolute, drive/UNC, non-ASCII, control.
- Symlink/reparse point на каждом каталоге и файле; замена path component между операциями.
- Небезопасные mode/owner/DACL roots, каждого промежуточного каталога, key, manifest и signature.
- Размер >1 MiB, подмена размера/типа файла, короткое/изменяющееся чтение.
- Отсутствующие manifest/signature/key; неизвестный key ID; повреждённые key/signature.
- Валидная подпись при mismatch ожидаемого SHA-256; изменение одного байта после подписи; invalid signature.
- Unknown JSON fields, неверные типы/version/scope/profile/protocol/generation.
- Empty bindings, duplicate point_id, duplicate Modbus tuple, overlapping Modbus ranges, duplicate BACnet tuple, invalid protocol ranges.
- На любой ошибке не создаются endpoint/lane; HostInstance остаётся Prepared.
- Linux и Windows CI обязательны. Linux тесты не доказывают Windows reparse/DACL безопасность.

## 9. Статус и следующие этапы

Этот ADR фиксирует контракт, но не реализует resolver, trust store, подписывающий pipeline или provisioning. Реализация принимается только после Linux и Windows Rust tests и fault-injection.

Следующий implementation slice: Ed25519 dependency, platform-safe handle opening, bounded read, strict Station Manifest v1 parser, digest/signature/scope verification и negative tests. Production `RegistryDriverAdmissionAuthority` — отдельный этап; каждое admission evidence должно иметь реальный источник, отсутствие источника означает отказ.
