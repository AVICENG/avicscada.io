# Перенос AVIC Security на Rust — контракт совместимости

**Источники текущей семантики:** avic_core/security/auth.py, avic_core/security/rbac.py, avic_core/security/secret_store.py, docs/security/RBAC_ROLE_MATRIX_DEV98_RU.md.

Этот документ фиксирует поведение, которое Rust должен заменить до удаления Python SecurityManager. Он не утверждает, что перечисленные функции уже перенесены.

## Существующие гарантии, которые нельзя потерять

### Учётные записи и пароль
- SQLite users, case-insensitive unique username, enabled flag.
- Argon2id/argon2-cffi параметры текущего PasswordHasher: time_cost=3, memory_cost=65536 KiB, parallelism=2.
- Пароль 12–1024 символа, обязательны lower/upper/digit.
- Первичный bootstrap system administrator выполняется ровно один раз; marker закрывает повторный bootstrap.
- Generic login failure не раскрывает существование пользователя; неизвестный username проходит dummy password hash.
- Счётчик неудачных входов, блокировка после 5 попыток на 15 минут (настраиваемые параметры), reset после успешного входа.

### Сессии
- Session TTL по умолчанию 8 часов, idle timeout 30 минут; idle не может превышать абсолютный TTL.
- Browser получает opaque random token и отдельный CSRF token; SQLite хранит только SHA-256 hashes.
- Проверяются revoked, enabled user, absolute expiry, idle expiry и break-glass expiry.
- Поддерживаются revoke одного токена и revoke всех сессий пользователя.
- Смена пароля отзывает все сессии.
- CSRF token проверяется отдельно от session token.
- Cookie issuance и host middleware должны использовать HttpOnly, SameSite и Secure в зависимости от реального transport; reverse-proxy trust нельзя принимать от непроверенных forwarded headers.

### MFA и recovery
- TOTP RFC 6238, 6 цифр, 30-секундный шаг, окно ±1 шаг.
- Незавершённая MFA enrollment блокирует login.
- MFA secret шифруется AES-256-GCM через AVIC SecretStore с AAD totp:<user_id>; key provisioning не должен автоматически перегенерировать потерянный ключ.
- Legacy plaintext MFA требует явной транзакционной миграции; никакого молчаливого fallback.
- Recovery codes одноразовые, в БД только SHA-256 hash; выпуск требует активной MFA-сессии и повторного password+TOTP подтверждения.
- Key rotation re-encrypts every MFA secret transactionally; provider switches only after commit.

### Break-glass
- Только enabled system administrator.
- Password + одноразовый recovery code + обязательная причина 12–500 символов.
- TTL 60–900 секунд (по умолчанию 900); все другие сессии этого пользователя отзываются.
- Break-glass не создаёт новых RBAC прав.
- Начало/использование recovery codes журналируется.

### RBAC и scope
- Role templates expand to explicit permission IDs.
- Роль не даёт доступ к ресурсам без отдельного scope grant.
- Scope: installation, project, station.
- System administrator получает permission wildcard и явные wildcard scope sets.
- Сохранить avic_viewer, avic_operator, avic_senior_operator, avic_engineer, avic_security_admin и legacy roles; инженерные роли не получают операторские команды автоматически.
- Каждая API операция проверяет permission ID и конкретный resource scope на сервере. UI visibility не является защитой.

## Что уже сделано в Rust HTTP Host

- SessionVerifier injectable contract; default DenyAllSessions.
- Opaque session cookie parser rejects missing, duplicate, malformed and non URL-safe values.
- Middleware separates coarse api:read / api:write; mutations require same-origin and session-bound CSRF token with constant-time comparison.
- SessionPrincipal carries permission IDs, installation/project/station scope sets and MFA assurance bit.
- require_permission() enforces permission and scope independently; wildcard permission alone does not imply wildcard scope.
- Unit tests cover cookie parsing, CSRF compare, Origin match, permission denial and scope mismatch/wildcards.
- `rust/avic-security-store` provides SQLite/WAL storage, Argon2id password hashing with legacy parameters (t=3, m=65536 KiB, p=2), one-time administrator bootstrap, dummy unknown-user path, configurable lockout, opaque SHA-256-hashed session/CSRF tokens, absolute/idle expiry, revocation, password-change revocation and role-template expansion.
- Rust SecretStore implements the Python-compatible AES-256-GCM v1 envelope and AAD exactly; TOTP RFC 6238 (6 digits/30 seconds/±1), pending enrollment, explicit transactional legacy plaintext migration and atomic encrypted-key rotation are implemented.
- Recovery-code issue requires an active MFA-verified session plus password/TOTP reauthentication; only hashes are stored and code consumption is one-time. Security audit sink is not yet connected.
- The Rust store initializes the compatible user/role/grant/session/meta/recovery schema and adds missing break-glass columns without dropping existing rows. It does not yet perform a full Python DB cutover or data audit.
- `PersistentSessionVerifier` adapts the persistent store to the HTTP Host; CSRF comparison uses the stored digest, not the raw CSRF token.
- Login/logout HTTP routes and secure cookie issuance/clearing remain unimplemented. Windows DPAPI/ACL key provisioning remains unimplemented; Windows file-key APIs fail closed. Break-glass, security audit persistence, recovery-code audit, role/grant administration APIs and full DB cutover/rollback remain open. MFA accounts fail closed unless Rust SecretStore is configured and an active TOTP is supplied; pending/legacy unconverted secrets cannot log in.

## Порядок реализации Rust replacement

1. Security storage crate: SQLite schema/migrations, transaction boundaries, WAL, foreign keys, bounded DB busy timeout; no plaintext session/recovery tokens.
2. Password/account service: Argon2id verify/hash, password policy, one-time bootstrap, account lockout, generic failure timing mitigation.
3. Session service: random opaque token + CSRF, hash-at-rest, absolute/idle expiry, revocation, password-change revocation, typed session verifier adapter for HTTP Host.
4. RBAC service: port role templates and scoped grants; per-domain permission IDs and scope tests.
5. SecretStore envelope and MFA base: Python-compatible AES-256-GCM v1 envelope/AAD, TOTP, pending enrollment, explicit legacy plaintext migration and atomic key rotation — IMPLEMENTED; Windows key provider remains open.
6. Recovery-code base: MFA-session + password/TOTP gated issuance, hash-at-rest and one-time consumption — IMPLEMENTED; audit sink and break-glass integration remain open.
7. HTTP integration: login/logout/session status, secure cookie issue/clear, CSRF token delivery, rate limits and audit; keep domain API closed until each route has domain permission and scope.
8. Cutover: migrate existing SQLite data in-place with backup/rollback, compare auth behavior, run Linux+Windows tests, then retire Python SecurityManager.

## Acceptance gates

- No Python imports/processes/dependencies for Security in the final runtime.
- Existing users/roles/grants/sessions are migrated or safely invalidated with explicit operator notice; no silent loss of security policy.
- Argon2 verification and hash upgrade tests; lockout, disabled account, generic errors, session expiry/idle/revocation tests.
- TOTP vectors and ±1 step tests; wrong AAD/key/tamper tests for AES-GCM; recovery one-time use; break-glass expiry/reason/audit tests.
- RBAC matrix and station/project/installation scope negative tests.
- Windows ACL and Linux permissions/key handling tested; clean install/bootstrap and upgrade/rollback tested.
- No permanent master/developer backdoor. Break-glass is explicit, time-limited, audited and recovery-code-gated.

## Status

- SPECIFIED: compatibility behavior and Rust migration order.
- IMPLEMENTED: initial Rust identity store, Argon2id, session/CSRF hashes, lockout, RBAC role expansion/scopes, Python-compatible AES-256-GCM envelope, TOTP enrollment/login verification, explicit legacy-secret migration, atomic key rotation and gated one-time recovery codes.
- TESTED: unit tests are authored; latest Linux/Windows CI for the Security Store is queued/pending. No PASS is claimed.
- ACCEPTED: NO — Windows DPAPI/ACL provider, login/logout HTTP endpoints/cookies, break-glass + audit, recovery audit, full legacy DB backup/reconciliation/rollback, security review and production cutover remain open.
