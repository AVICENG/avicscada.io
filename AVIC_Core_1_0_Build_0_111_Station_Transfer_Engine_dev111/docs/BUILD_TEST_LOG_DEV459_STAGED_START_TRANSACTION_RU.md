# DEV459 — Non-blocking staged StartDriverInstance

## IMPLEMENTED

1. Удалён синхронный staged-start path с двумя 10-секундными циклами ожидания внутри Host Control dispatcher.
2. Добавлен `StagedStartDriverInstance` с фазами `AwaitReady` и `AwaitRunning`. `HostControlRuntime` хранит pending transactions и продвигает их по одному шагу на dispatcher tick. Единственный Supervisor owner thread не блокируется ожиданием READY/RUNNING.
3. Start transaction:
   - проверяет Prepared state, trusted ProvisionedManifest, artifact generation и protocol admission;
   - вызывает `start_deferred`;
   - получает runtime epoch только от `WorkerSupervisor::generation` и повторно проверяет его на каждом tick;
   - после authenticated READY получает OS-verified `ProcessIdentity`;
   - вызывает checked `SessionHandshakeAuthority`;
   - выполняет `prepare_binding → worker_ready → activate_binding`;
   - активирует platform endpoint с Runtime monotonic clock;
   - собирает final configure payload из trusted point bindings и свежего endpoint descriptor;
   - вызывает `inject_config_before_configure → resume_startup`;
   - ждёт подтверждённый Running без блокирующего цикла;
   - атомарно прикрепляет descriptor/session и записывает durable Active, после чего передаёт lease endpoint manager.
4. Добавлены отдельные 10-секундные deadlines для READY и RUNNING phases.
5. Rollback выполняется в порядке C → B → A:
   - C: lease cleanup и повторный platform disarm при endpoint activation attempt;
   - B: exact-session revoke;
   - A: Supervisor stop с подтверждённым OS reap;
   - B2: Runtime `confirm_process_reaped` против исходного ProcessIdentity.
6. При чистой компенсации instance возвращается/остаётся Prepared; ложный Stopped не записывается. При ошибке компенсатора, reap confirmation, table cleanup или неопределённом durable Active выполняется durable Quarantined; при ошибке persistence Host fail-closed.
7. Добавлен `clear_data_plane_provisioning`, который удаляет staged endpoint/config только после Runtime revoke и OS reap; ProvisionedManifest сохраняется для безопасного retry.
8. Прямой вызов `StartDriverInstance` через обычный dispatch запрещён: запуск доступен только через HostControlRuntime pending transaction.
9. Добавлены тесты preflight без manifest, deferred spawn failure без side effects, direct-dispatch bypass rejection и shared-clock endpoint adapter.

## TESTED

Тесты добавлены, но не запускались. Нет подтверждённых cargo test/cargo fmt/cargo clippy результатов на exact HEAD. GitHub Actions workflow runs и combined status не опубликованы.

## NOT IMPLEMENTED / NOT ACCEPTED

- Нет production реализации `SessionHandshakeAuthority` с service-pinned SecretStore, реальным mutual IPC handshake и replay guard.
- Нет positive end-to-end staged Start теста с реальным C Worker READY → Runtime binding → UDS/Named Pipe → CONFIGURE → RUNNING.
- Нет полного fault-injection покрытия каждой точки C/B/A rollback.
- Нет подтверждённых Windows/Linux сборок и soak/hardware acceptance.
- PR #145 остаётся Draft и не должен merge без явного разрешения.

## ACCEPTANCE

**NOT ACCEPTED.** DEV459 фиксирует реализацию orchestration path, но production readiness не повышается до exact-HEAD CI, positive E2E и полного fault-injection.
