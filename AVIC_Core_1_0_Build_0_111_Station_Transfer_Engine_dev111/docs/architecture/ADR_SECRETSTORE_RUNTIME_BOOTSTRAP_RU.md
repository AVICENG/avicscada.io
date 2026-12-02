# ADR: защищённое provision-ирование SecretStore → Rust Station Runtime

**Статус:** PROPOSED / PARTIALLY IMPLEMENTED — Linux peer-attestation primitives добавлены; listener, protocol, SecretStore wiring и production startup отсутствуют  
**Область:** DEV350A, PR #128  
**Нормативная граница:** Python AVIC Core владеет SecretStore и политикой provision-ирования; Rust Station Runtime принимает provisioned credentials и владеет их использованием в Station Control Admission. Rust Supervisor остаётся единственным владельцем lifecycle процессов Workers.



## Текущий кодовый срез (2026-12-02)

Добавлен `rust/avic-system-runtime/src/credential_bootstrap_peer.rs` (Linux-only) и экспортирован из crate:

- `LinuxCredentialBootstrapListener::bind` создаёт отдельный UDS endpoint в Host-owned canonical directory; каталог переводится в проверенный режим 0710 для разрешённой группы, socket получает проверенные owner/group/mode 0660. Существующий socket path не удаляется и не переиспользуется; cleanup удаляет только тот inode, который создал этот listener.\n- `accept_attested_until` возвращает поток только после OS peer attestation; до этого listener не читает ни одного байта. `SO_PEERCRED` извлекается до любого чтения payload; UID/GID сравниваются с точным allowlist.
- Используется `SO_PEERPIDFD` (Linux 6.5+), который привязывает pidfd к процессу, установившему именно это Unix socket соединение. Обычный `pidfd_open(SO_PEERCRED.pid)` намеренно не используется: PID мог бы быть переиспользован между двумя вызовами.
- PID из fdinfo проверяется на соответствие SO_PEERCRED; процесс starttime из `/proc/<pid>/stat` читается до и после SHA-256 чтения открытого `/proc/<pid>/exe`; pidfd проверяется на живое состояние.
- При отсутствии SO_PEERPIDFD или возможности проверить process identity функция завершает работу отказом. Никакого fallback на UID/GID-only admission нет.
- Добавлены unit tests для парсинга starttime при пробелах/скобках в comm, malformed starttime, attestation текущего процесса, неправильного executable digest и нулевого allowlist digest.

- Добавлен `credential_bootstrap_protocol.rs`: bounded binary batch decoder (magic/version, 1 MiB frame ceiling, 1..1024 entries, bounded UTF-8 fields, 32..4096-byte secrets, strict trailing-byte rejection). Он проверяет trusted Station/Artifact/Generation/Supervisor Epoch против caller-supplied scope, отвергает zero transaction/challenge, duplicate key/session IDs, malformed revisions/digests и создаёт только `ProvisionedStationControlCredential` objects с epoch template=0.
- Временные secret slices копируются в `Zeroizing<Vec<u8>>`; на ошибке parsing они очищаются при drop, а при успешном decode владение переходит в credential type с собственным zeroizing Drop. Debug output redacts challenge and never prints credentials/secrets.

- `LinuxCredentialBootstrapListener::serve_one_until` теперь связывает primitive в один полный Linux exchange: OS peer attestation → challenge frame → bounded length-prefixed payload → decode с zeroization → одноразовый challenge consume → атомарный `StationControlAdmission` provider swap → ACK. Все операции чтения/записи используют один absolute deadline через nonblocking socket + poll; payload не читается до attestation. Неверный OS peer отклоняется без чтения и listener продолжает ожидать разрешённого peer в пределах deadline.
- Добавлен read-only `active_generation()` у provisioned provider и `active_provisioned_generation()` у StationControlAdmission. После потерянного ACK вызывающая сторона может проверить, активирован ли ожидаемый Artifact Generation, не читая credentials. Это локальный API; отдельный удалённый status RPC и durable transaction-result journal пока не реализованы.
- ACK выдаётся только после успешной атомарной замены. Если ACK теряется после commit, результат для отправителя неоднозначен: он должен запросить активный Generation перед повторной попыткой; durable transaction-result journal пока не реализован.
- Добавлен одноразовый `BootstrapChallenge`: 256-bit CSPRNG nonce + 128-bit transaction ID, привязка к Station/Artifact/Generation/Supervisor Epoch и TTL не более 30 секунд. Challenge frame не содержит секретов; после первого apply-attempt challenge сгорает даже при неверном/просроченном payload. Повторное применение отвергается; сравнение nonce/transaction ID выполняется constant-time.
- Decoder теперь принимает mutable frame buffer и гарантированно zeroize-ит весь входной бинарный payload при успехе и при любой ошибке; отдельные secret copies также zeroize-ятся.
- Добавлен атомарный `ProvisionedStationControlCredentialProvider::replace_all`: строит полный candidate set заранее, требует неизменный Station/Artifact, строго возрастающий Generation и совпадение с live Supervisor Epoch, затем меняет весь map под одним mutex. Ошибка/дубликат/rollback не меняют действующий набор.
- `BootstrapChallenge::apply_to_admission` направляет замену в тот же provisioned provider, который используется общим `StationControlAdmission` для UDS и Named Pipe; отдельный параллельный credential map не создаётся.
- Тесты покрывают успешную активацию нового Generation, старый ключ после swap, duplicate candidate без частичной мутации, stale Epoch, Generation rollback, чужой Station, challenge replay, challenge mismatch, expiry и вызов через StationControlAdmission.

Ограничение: listener и peer attestation теперь реализованы как отдельный низкоуровневый transport primitive, но он пока не подключён к StationRuntimeNode/SecretStore, выполняет одноразовую challenge/replay admission и атомарную замену credential map, но пока не подключён к Linux listener/SecretStore production startup. Это не production-ready bootstrap lifecycle. Требуется отдельный bounded binary protocol + one-shot challenge/replay + atomic credential-set swap + SecretStore call-site + Windows equivalent + startup wiring. Linux kernels без SO_PEERPIDFD (в частности, до 6.5) пока не поддерживаются этим строгим путём.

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
