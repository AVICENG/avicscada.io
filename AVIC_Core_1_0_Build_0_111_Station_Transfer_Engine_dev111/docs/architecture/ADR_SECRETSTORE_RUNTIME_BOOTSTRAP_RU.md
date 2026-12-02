# ADR: защищённое provision-ирование SecretStore → Rust Station Runtime

**Статус:** PROPOSED / PARTIALLY IMPLEMENTED — Linux UDS listener, bounded protocol, one-shot challenge и atomic provider apply реализованы; Windows, SecretStore wiring и production startup отсутствуют  
**Область:** DEV350A, PR #128  
**Нормативная граница:** Python AVIC Core владеет SecretStore и политикой provision-ирования; Rust Station Runtime принимает provisioned credentials и владеет их использованием в Station Control Admission. Rust Supervisor остаётся единственным владельцем lifecycle процессов Workers.



## Текущий кодовый срез (2026-12-02)

Реализован Linux-only bootstrap transport в `rust/avic-system-runtime/src/credential_bootstrap_peer.rs` и bounded binary protocol в `credential_bootstrap_protocol.rs`.

- `LinuxCredentialBootstrapListener::bind` создаёт UDS endpoint только в canonical Host-owned directory. Проверяются inode/owner/group/mode; directory policy — 0710 для разрешённой группы, socket — 0660. Существующий socket path не удаляется и не переиспользуется; cleanup удаляет только inode, созданный данным listener.
- До чтения payload извлекаются `SO_PEERCRED`, UID/GID и `SO_PEERPIDFD`. PIDFD привязан ядром к процессу, который установил именно это соединение; рacy `pidfd_open(SO_PEERCRED.pid)` не используется. PID из fdinfo сверяется с SO_PEERCRED PID.
- Process starttime из `/proc/<pid>/stat` проверяется вокруг SHA-256 чтения открытого `/proc/<pid>/exe`. Executable size ограничен 128 MiB. PIDFD удерживается на протяжении exchange; process liveness, starttime и executable device/inode перепроверяются на границах I/O/apply. SHA-256 сверяется с allowlist при начальной attestation по открытому executable descriptor. При отсутствии SO_PEERPIDFD или невозможности подтвердить identity — fail closed. Требуется Linux kernel 6.5+.
- Listener ограничивает одновременные exchange четырьмя и бюджет отклонённых OS peers шестьюдесятью четырьмя на одну попытку. Непрошедший peer отбрасывается без чтения его payload.
- `serve_one_until` выполняет полный Linux exchange: attestation → challenge → bounded length-prefixed payload → decode/zeroize → one-shot challenge consumption → atomic `StationControlAdmission` provider swap → ACK. Nonblocking socket I/O использует один absolute deadline через poll. Возвращается non-secret `BootstrapApplyReceipt` с peer identity, transaction ID, scope, Generation, Epoch и числом credentials.
- Challenge содержит 256-bit CSPRNG nonce и 128-bit transaction ID, привязанные к Station/Artifact/Generation/Supervisor Epoch; TTL ограничен 30 секундами. Первое применение сжигает challenge даже при неверном или просроченном payload. Nonce/transaction ID сравниваются constant-time и очищаются при Drop.
- Decoder ограничивает frame 1 MiB, entries 1..1024, UTF-8 поля и secret 32..4096 bytes; отвергает truncation, trailing bytes, duplicate key/session IDs, неподдерживаемый AVCS protocol version, неверный scope/epoch/generation. Входной frame zeroize-ится при любом исходе; secret buffers и provisioned credentials также очищаются.
- `ProvisionedStationControlCredentialProvider::replace_all` строит полный candidate set до блокировки, сохраняет Station/Artifact, требует строго возрастающий Generation и совпадающий live Supervisor Epoch, затем меняет весь набор под одним mutex. Ошибка не оставляет частично применённые credentials. Challenge может применить набор только через тот же provider, который использует общий `StationControlAdmission`.
- `active_generation()` и `active_provisioned_generation()` дают локальный read-only способ сверить Generation после потерянного ACK. Удалённый status RPC и durable transaction-result journal пока отсутствуют.

**Проверки:** добавлены unit и Linux UDS end-to-end tests для peer attestation, starttime parser, executable digest, challenge framing, bounded payload, atomic activation, Generation/Epoch fencing, replay, mismatch, expiry, zeroization и ACK после commit. Эти тесты ещё не объявляются прошедшими: требуется PASS exact-HEAD Linux CI. Windows CI также обязателен.

**Открытые production blockers:** Windows Named Pipe bootstrap с явным DACL, PID + process creation-time + token SID + executable identity; Python SecretStore decrypt-to-bootstrap caller без промежуточного plaintext файла/env/CLI/обычного JSON IPC; production startup wiring и lifecycle/shutdown listener; удалённая ACK-loss reconciliation/durable transaction result; fencing/revocation уже установленных session keys при смене credential set. До закрытия этих пунктов bootstrap не считается production-ready.
 
## Решение

Передача provisioned Station Control credentials из Python в отдельный Rust Station Runtime выполняется только через отдельный локальный OS-authenticated bootstrap endpoint. Это отдельный протокол и отдельный endpoint, не обычный AVCS control handshake и не Worker IPC.

Запрещено передавать секреты:
- в обычном JSON IPC, CLI arguments, environment variables, логах или диагностике;
- через файлы конфигурации, временные файлы или command-line параметры;
- используя ключ AES-256-GCM SecretStore как IPC/HMAC ключ;
- через unauthenticated fallback, loopback TCP или автоматически открытый сетевой listener.

## Установление доверия до чтения payload

### Linux

1. Runtime создаёт AF_UNIX socket в заранее provisioned каталоге с проверенными владельцем и правами; каталог и socket не должны быть доступны посторонним субъектам.
2. До чтения первого байта payload сервер получает `SO_PEERCRED` и проверяет точные ожидаемые UID/GID.
3. Сервер фиксирует PID и проверяет process start token из `/proc/<pid>/stat`, чтобы исключить PID reuse.
3a. Для точной привязки PID к процессу, который открыл socket, требуется Linux kernel с `SO_PEERPIDFD` (Linux 6.5+). Сервер получает pidfd непосредственно через `getsockopt(SO_PEERPIDFD)`, сверяет его PID через `/proc/self/fdinfo` и удерживает pidfd до завершения bootstrap. Fallback через `pidfd_open(SO_PEERCRED.pid)` запрещён из-за окна PID-reuse между чтением peer credentials и открытием pidfd; если kernel не поддерживает SO_PEERPIDFD, bootstrap недоступен и должен fail closed.
4. Сервер открывает executable peer через проверяемый procfs descriptor и вычисляет SHA-256 по открытому объекту; путь/ссылка не должны повторно разрешаться после проверки.
5. UID/GID, start token и executable digest должны совпасть с deployment allowlist. Если procfs/peer identity недоступны — fail closed.

### Windows

1. Runtime создаёт локальный Named Pipe с явным DACL, допускающим только ожидаемую service identity и необходимые системные principals. Нельзя полагаться на default DACL.
2. До чтения payload сервер получает PID через `GetNamedPipeClientProcessId`, открывает процесс и token, проверяет SID через `GetTokenInformation(TokenUser)` и удерживает process handle на всё время проверки.
3. Проверяется process creation time через `GetProcessTimes`; PID перепроверяется на том же pipe instance.
4. Проверяется SHA-256 исполняемого образа по открытому handle/проверяемому объекту, без повторного открытия по недоверенному пути.
5. SID, creation time и executable digest сверяются с deployment allowlist. Отсутствие API/прав/достоверной identity означает fail closed.

## Bootstrap protocol

- Отдельная версия протокола и отдельная domain separation строка: `AVIC-STATION-CREDENTIAL-BOOTSTRAP-V1`.
- Бинарный length-prefixed framing; фиксированный byte order; жёсткий верхний предел полного сообщения, числа credential entries, размера key ID, capability digest и каждого secret.
- Строгая схема: неизвестные поля, повторяющиеся key ID, дублирующиеся записи, trailing bytes, некорректные длины, неверная версия и некорректный UTF-8 в текстовых полях отклоняются.
- Runtime выдаёт CSPRNG challenge не менее 128 бит, связанный с одноразовым bootstrap transaction ID, Supervisor epoch, Station identity и deployment Artifact ID/Generation.
- Provisioner подтверждает challenge; транзакция может быть принята ровно один раз. Повтор, истечение срока, disconnect до commit, неверный epoch или Generation mismatch приводят к отказу без частичного применения.
- Credentials передаются только после OS peer authentication. OS identity не заменяется секретом, переданным в самом bootstrap payload.
- Runtime валидирует весь набор до публикации; затем атомарно заменяет provision set через Station Runtime owner path. Нельзя допустить частичное обновление Admission.
- Все временные secret buffers и отвергнутые payload buffers очищаются через zeroize/эквивалент. Секреты и payload не включаются в ошибки, tracing или audit records; аудит содержит только transaction ID, peer identity fingerprint, result и Artifact/Generation/Epoch.
- Bootstrap endpoint закрывается/переходит в обслуживающий режим после успешного provision; повторное provision требует новой явной авторизации deployment lifecycle. Restart не должен самовольно создавать permissive endpoint.

## SecretStore boundary

Python расшифровывает только конкретные provisioned Station Control secrets по их строгим AAD contexts. Ключ SecretStore остаётся исключительно ключом AES-256-GCM at-rest и никогда не передаётся Runtime. Необходимы отдельные deployment allowlist данные: ожидаемая service identity, executable SHA-256, Station, Artifact ID и Generation.

Секреты должны иметь ограниченный срок/область применения и быть связаны с key_id, Station/Worker/Driver/Artifact/Generation/Session/revision и актуальным Supervisor epoch. Runtime обязан сверить epoch с live SupervisorEpochSource; caller-provided epoch не является источником доверия.

## Failure semantics

Любая ошибка peer identity, process identity, executable digest, challenge, replay, epoch, Generation, framing, bounds, timeout, disconnect или atomic apply:
- не меняет текущий активный provision set;
- не открывает legacy или unauthenticated fallback;
- не публикует частично загруженные credentials;
- не освобождает существующий активный набор до успешного атомарного commit нового;
- возвращает bounded error без секретных данных.

## Required verification before ACCEPTED

1. Linux UDS: unauthorized UID/GID, PID reuse/start-token mismatch, executable digest mismatch, socket path/symlink substitution, malformed/truncated/oversized frames, replayed challenge, timeout and disconnect-before-commit.
2. Windows Named Pipe: unauthorized SID, PID substitution, creation-time mismatch, executable digest mismatch, DACL rejection, wrong pipe instance, malformed/truncated/oversized frames, replay and timeout.
3. Both OS: wrong Station, Artifact ID, Generation, Supervisor epoch, duplicate key ID, partial payload, duplicate commit, concurrent provision attempts and process restart.
4. Assert unauthorized peers send/receive zero credential payload bytes before OS admission.
5. Assert no secret appears in logs, errors, audit events, process arguments, environment, temporary files or normal AVCS IPC.
6. Assert atomicity: injected failure at every parse/validate/apply stage leaves the previous provision set unchanged.
7. Assert all temporary and rejected secret buffers are zeroized; active credentials are zeroized on replacement and Runtime shutdown.
8. Run exact-HEAD Linux and Windows CI plus native integration/fault-injection tests.

## Architecture gates

- [x] Control Plane / Data Plane separation preserved: bootstrap is control-plane only; telemetry never transits Supervisor.
- [x] Rust Supervisor remains sole Worker process lifecycle owner.
- [x] Rust Station Runtime remains owner of Station Control Admission and active provision set.
- [x] Artifact ID/Generation and Supervisor Epoch are bound into bootstrap transaction.
- [ ] Linux OS bootstrap implemented and negative tests pass.
- [ ] Windows OS bootstrap implemented and negative tests pass.
- [ ] SecretStore integration and production deployment/startup call-site implemented.
- [ ] Exact-HEAD Linux/Windows CI passes.
- [ ] Atomic replacement, restart and zeroization fault tests pass.

**Readiness:** PARTIALLY IMPLEMENTED / NOT PRODUCTION READY. Linux UDS peer attestation, bounded challenge/decode/apply/ACK exchange, atomic provision-set replacement and local active-Generation inspection are implemented in code with tests added. Exact-HEAD Linux CI has not yet been observed passing. Windows Named Pipe bootstrap, Python SecretStore decrypt/provision caller, service startup wiring, remote ACK-loss reconciliation and fencing/revocation of already-established session keys remain open. PR #128 remains Draft and must not be merged as production-ready.
