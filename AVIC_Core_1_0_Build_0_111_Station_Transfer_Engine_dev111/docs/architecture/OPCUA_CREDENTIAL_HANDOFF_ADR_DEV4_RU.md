# ADR DEV4 — безопасная выдача OPC UA credential C Worker

Статус: **HOST CONTRACT FOUNDATION ADDED / OS HANDOFF NOT IMPLEMENTED / NOT ACCEPTED**.

## 1. Контекст

OPC UA Client требует:
- доверенный набор серверных сертификатов и issuer certificates;
- CRL/revocation material согласно политике PKI;
- client application certificate;
- соответствующий private key.

Обычный DriverInstance config содержит только opaque refs:
- `server_trust_ref`;
- `client_identity_ref`.

Python SecretStore в Core использует AES-256-GCM, но это не даёт C Worker права читать его файлы/ключи. Rust Host не должен получать секрет через обычный IPC JSON, argv, environment или временный файл.

## 2. Принятое решение

Секрет выдаётся Rust Host как краткоживущий одноразовый OS capability через отдельный inherited anonymous pipe/handle:

`Core trusted secret provider → Rust Host credential provider → one-shot OS pipe/handle → OPC UA C Worker`

1. Python/Core разрешает ссылку на credential в рамках RBAC, проекта и Driver Instance. Передаёт Host только opaque ref и проверенный scope по аутентифицированному Host Control каналу; raw secret не входит в Driver IPC config.
2. Rust Host credential provider получает материал из service-owned provider. Реальный backend/ключевой custody должен быть отдельным implementation gate; существующий Python SecretStore сам по себе не считается доступным Rust Host.
3. Host создаёт отдельный однонаправленный pipe до запуска Worker. Child получает только read end через точный OS inheritance allowlist.
4. Linux: отдельный FD, назначенный фиксированному номеру, родительский FD остаётся CLOEXEC; Worker немедленно устанавливает FD_CLOEXEC после получения.
5. Windows: отдельный anonymous pipe HANDLE, включённый в PROC_THREAD_ATTRIBUTE_HANDLE_LIST; не расширять общий список унаследованных handles.
6. IPC stdin/stdout/stderr остаются исключительно Driver SDK framing. Credential bytes не смешиваются с обычным IPC.
7. Host выдаёт bundle только после READY, успешной Runtime ActivateBinding и измерения ProcessIdentity. Lease привязан к точным WorkerScope, Driver Instance, Artifact ID/generation, Runtime generation, epoch, session_id и ProcessIdentity.
8. Pipe закрывается после единственной передачи. Повторная выдача требует нового staged session и новой lease. Никакого повторного использования старого pipe/handle после restart.
9. Worker валидирует версию/длины/тип материала, сопоставляет сертификат и private key и загружает их в open62541; не пишет их в stdout/stderr, IPC diagnostics или crash telemetry.
10. Host отзывает lease при timeout/STOP/restart и не помечает Worker активным при неполной передаче. Неуспешная очистка ведёт к Quarantined.

## 3. Формат bundle

Отдельный бинарный протокол `AVIC-OPCUA-CREDENTIALS-V1`, не JSON:
- фиксированный magic и версия;
- total length с жёстким верхним пределом;
- TLV поля с checked arithmetic;
- trust anchors (DER), issuer certificates (DER), CRLs (DER);
- client certificate (DER);
- private key (PKCS#8 DER);
- SHA-256 digest полного payload для обнаружения повреждения;
- запрещены произвольные пути, URL, shell fragments, passphrases в argv/env.

Лимиты Rust API v1:
- trust anchors ≤ 64;
- issuer certs ≤ 64;
- CRLs ≤ 64;
- суммарный trust/revocation material ≤ 1 MiB;
- certificate ≤ 64 KiB;
- private key ≤ 64 KiB;
- lease TTL ≤ 5 минут (обычный Session lease должен быть короче и продлеваться только через новую проверку).

Digest обнаруживает повреждение, но не заменяет проверку цепочки, EKU, application URI, hostname/SAN, срока действия, key usage и revocation policy.

## 4. Host API foundation в DEV4

В `rust/avic-system-runtime/src/opcua_credentials.rs` добавлены:
- `OpcUaCredentialLeaseRequest` — exact WorkerScope, artifact/runtime generations, epoch, session и измеренный ProcessIdentity;
- `OpcUaCredentialMaterial` — ограниченные сертификатные наборы и PKCS#8 key bytes;
- `OpcUaCredentialLease` — TTL и проверка точного request binding;
- `OpcUaCredentialProvider` — узкий интерфейс для service-owned secret provider;
- redacted Debug и Zeroizing для сертификатного/ключевого материала;
- unit tests source для scope/process binding, expiry, TTL, size limits и redaction.

Это пока контракт и in-memory model, а не работающий secret provider или handle transport.

## 5. Fail-closed правила

- Missing/unknown reference, expired/revoked credential, malformed DER, key/certificate mismatch, invalid EKU/application URI, trust failure, CRL failure, lease expiry, process identity mismatch → отказ.
- Запрещены TOFU, anonymous endpoint, SecurityPolicy None и downgrade.
- Worker не читает SecretStore, файлы лицензии, registry credentials или произвольные пути.
- Никакой private key не попадает в обычный Driver SDK config, stdout/stderr, logs, test snapshots, CI artifacts или crash report.
- Credential lease не заменяет OPC UA certificate validation и не делает SecureChannel автоматически доверенным.

## 6. Не реализовано

- Rust service-owned secret provider/backend и интеграция с Python Core SecretStore;
- безопасный authenticated Host Control запрос на разрешение refs;
- generic inherited secret pipe в `process_host.rs` на Linux и Windows;
- one-shot bundle encoder/decoder в Rust и C;
- cryptographic certificate/key matching, X.509 validation, hostname/application URI checks, CRL enforcement;
- open62541 secure session;
- certificate rotation/revocation during active session;
- OS tests Linux/Windows и fault injection.

До выполнения этих пунктов OPC UA C Worker не может открывать production SecureChannel. Его `start` остаётся fail-closed.

## 7. Acceptance matrix

| Проверка | Gate |
|---|---|
| Неизвестный credential ref | reject before Worker receives material |
| Scope / artifact generation / runtime generation / session mismatch | reject |
| PID reuse / start token mismatch / executable digest mismatch | reject |
| Expired or >5 min lease | reject |
| Truncated / oversized / duplicate TLV / wrong digest | reject |
| Worker crash during transfer | close pipe, zeroize buffers, quarantine if reap uncertain |
| Parent/child handle inheritance | only exact intended Worker gets read handle |
| Windows/Linux handle leak to sibling Worker | reject |
| Secret in argv/env/IPC/stdout/stderr | zero occurrences |
| STOP/restart | old lease unusable; new session gets new lease |
| Trust/CRL/hostname/application URI failure | SecureChannel denied |

## 8. Связь со staged startup

Credential transfer разрешён только после:
`start_deferred → READY → ProcessIdentity → PrepareBinding → WorkerReady → ActivateBinding → credential lease → secure session → Configure/Resume`.

Если выбранный Worker design требует сертификат до READY, требуется отдельный bootstrap trust mechanism с тем же process identity/one-shot capability; передавать секрет в INITIALIZE запрещено. В текущем Worker lifecycle credential transfer размещается после Runtime binding и до первого OPC UA connect.

## 9. Статус

DEV4 добавил Host-side type contract и ADR. Ни один production credential не был прочитан, передан или установлен. Linux/Windows compilation, tests и hardware OPC UA interoperability не подтверждены.
