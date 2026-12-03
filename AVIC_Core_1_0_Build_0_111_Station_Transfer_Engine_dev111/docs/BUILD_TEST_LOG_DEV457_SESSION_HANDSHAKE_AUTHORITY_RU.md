# DEV457 — SessionHandshakeAuthority и RuntimeHandshakeAttestation

## База изменений

- PR: #145 (Draft, не объединять без отдельного разрешения)
- Исходный HEAD этапа: `243daa1c5dbf8a60833ca08a0997e4632eae3cab`
- Последний коммит этапа: `8f503f50b6c005b2a3601c3fbd834737b5bd7449`

## IMPLEMENTED

1. В `host_control.rs` добавлены:
   - `RuntimeHandshakeAttestation`, объединяющий `BindingDescriptor` и `VerifiedSession`;
   - `validate_against(scope, prepared, expected_runtime_epoch)` с проверкой station/worker/driver instance, artifact generation, runtime epoch, session id, control revision и полного совпадения `SessionContext`;
   - `SessionHandshakeAuthority` с контрактом взаимной аутентификации Supervisor ↔ Station Runtime;
   - обязательный checked-вызов `attest_ready_session_checked`: он отклоняет нулевой runtime epoch и невалидный OS `ProcessIdentity` до вызова authority, затем перепроверяет attestation на Host boundary.
2. `HostControlProvisioningDeps` содержит обязательный `Arc<dyn SessionHandshakeAuthority>`; production-конструктор требует передать authority явно. Отсутствие зависимости невозможно представить через этот тип.
3. `ProcessIdentity::validate` открыт внутри crate как `pub(crate)`, чтобы Host boundary мог проверять PID, start token и SHA-256 executable digest.
4. Добавлен test-only конструктор `VerifiedSession` для изолированных тестов проверки соответствия контекста. Он отсутствует в production builds.
5. Добавлены unit tests для:
   - нулевого и несовпадающего runtime epoch;
   - несовпадения station ID, worker ID и artifact generation между descriptor и VerifiedSession context;
   - нулевого PID, нулевого start token и неверной длины executable SHA-256;
   - отказа checked-вызова до обращения к authority при нулевом epoch или невалидном ProcessIdentity.

## NOT IMPLEMENTED — не считать production-ready

- Нет production-реализации `SessionHandshakeAuthority`, подключённой к service-pinned SecretStore и реальному IPC обмену.
- Не реализован `HostPlatformEndpointAdapter` для Linux UDS / Windows Named Pipe.
- Старый `StartDriverInstance` ещё не заменён staged startup transaction.
- Вызов checked authority gate должен быть включён непосредственно в staged Start до `prepare_binding`; текущий коммит вводит обязательный контракт и безопасную общую проверку, но ещё не завершает lifecycle wiring.

## TESTED

Unit tests добавлены, но не запускались в этой среде. На коммите `8f503f50b6c005b2a3601c3fbd834737b5bd7449` GitHub Actions workflow runs и combined status не опубликованы. Сборка Rust, Linux и Windows компиляция и тесты не подтверждены.

## ACCEPTANCE

**Не ACCEPTED.** До повышения статуса требуются:
1. успешные cargo fmt / cargo test / cargo clippy на exact HEAD;
2. Windows и Linux CI;
3. production SecretStore/IPC authority и replay protection;
4. интеграция checked handshake в staged Start;
5. fault injection на всех переходах и компенсациях.
