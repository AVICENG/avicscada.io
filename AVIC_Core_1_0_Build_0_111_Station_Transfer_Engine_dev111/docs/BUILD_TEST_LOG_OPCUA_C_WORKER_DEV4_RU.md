# OPC UA C Worker — DEV4 credential lease foundation

Статус: **HOST-SIDE SOURCE FOUNDATION ADDED / OS HANDOFF NOT IMPLEMENTED / NOT BUILD-VERIFIED / NOT CI-ACCEPTED**.

## Коммиты DEV4

- Rust Host credential lease model: `9ee3774be86ce728bc91d7577b7287dfd8e5e4ca`
- Export module: `0167169f035b3eea8a10663dbe67e3d75c572617`
- Checked trust bundle size arithmetic: `38f344974585ed1d668f255ed19d08751594651c`
- Credential handoff ADR: `461a7f2b3c79e35b67333183301d7d46d464afd7`

## Что добавлено

Файл `rust/avic-system-runtime/src/opcua_credentials.rs`:
- Request привязан к immutable WorkerScope, artifact_id/artifact_generation, runtime_generation, epoch, session_id и измеренному ProcessIdentity.
- Request требует валидную process identity и nonzero generations/epoch.
- Trust material ограничен по числу DER сертификатов/CRL и суммарному размеру.
- Client certificate и PKCS#8 private key ограничены по размеру.
- Буферы сертификатов и ключа хранятся через `Zeroizing<Vec<u8>>`; Debug выводит только REDACTED.
- Lease имеет bounded TTL до 5 минут и проверяет точное совпадение request + monotonic expiry.
- Provider определён узким trait `OpcUaCredentialProvider`; реализация backend пока отсутствует.
- Добавлены unit tests source: exact worker/session/process binding, expiry, max TTL, trust limits и redaction.

Документ `docs/architecture/OPCUA_CREDENTIAL_HANDOFF_ADR_DEV4_RU.md` фиксирует:
- отдельный one-shot anonymous pipe/handle для credential bundle;
- Linux FD / Windows HANDLE inheritance только по exact allowlist;
- запрет секретов в argv/env/обычном IPC/временных файлах;
- бинарный bounded TLV bundle, DER/PKCS#8 и SHA-256 integrity digest;
- выдачу только после READY + ProcessIdentity + Runtime ActivateBinding;
- fail-closed правила, rollback и acceptance matrix.

## Важное ограничение

Это не реализация реальной передачи сертификатов. Rust Host пока не подключён к Python SecretStore или другому service-owned secret backend. Generic secret pipe в `process_host.rs`, C decoder, X.509 validation, certificate/key matching, CRL checks и open62541 SecureChannel отсутствуют.

Нельзя включать OPC UA connect или объявлять secure session готовой. Worker должен оставаться fail-closed.

## Проверки

- Unit tests добавлены в исходник, но не запускались.
- Cargo fmt/test/clippy не запускались в этой среде.
- Linux: NOT YET CI-ACCEPTED.
- Windows: NOT YET CI-ACCEPTED.
- OPC UA hardware/server interoperability: не проверялась.

## CI gate

Добавлен `.github/workflows/opcua-c-worker-ci.yml`:
- Linux + Windows CMake configure/build/CTest;
- Linux + Windows Rust `cargo fmt -- --check`, `cargo test --all-targets`, `cargo clippy --all-targets -- -D warnings`;
- workflow ограничен OPC UA Worker и Rust credential contract paths.

После добавления workflow проверен Actions API для ветки: запусков **0**. Поэтому CI не считается запущенным и никаких PASS не заявляется. Требуется фактический Actions run с обоими OS jobs.

## Следующий этап DEV5

1. Добавить generic one-shot inherited secret pipe в Rust `WorkerProcess` для Linux и Windows, не ломая существующий serial handle path.
2. Добавить бинарный bundle encoder/decoder с checked TLV, digest, strict caps и zeroization.
3. Добавить C-side reader на отдельном inherited descriptor/handle.
4. Реализовать provider только после фиксации безопасного источника credential material и audit/ref authorization.
5. Только затем подключить open62541 X.509 trust validation + SecureChannel/Session.
