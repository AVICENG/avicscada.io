# Миграция AVIC Security из Python в Rust

## Источник поведения

Текущий источник функционального поведения — `avic_core/security` и тесты `test_security_manager.py`, `test_security_gateway.py`, `test_security_fastapi_adapter.py`, `test_secret_store.py`, `test_mfa_secret_encryption.py`, `test_security_recovery_breakglass.py`. Rust-реализация должна сохранять семантику, а не только имена API.

## Поэтапная карта

| Python-компонент | Целевая Rust-часть | Состояние |
|---|---|---|
| `rbac.py`: Principal, Scope, AuthorizationService | `avic-security-core::rbac` | IMPLEMENTED, CI pending |
| `auth.py`: role permission catalog | `avic-security-core::rbac::role_permissions` | IMPLEMENTED, parity tests authored |
| `auth.py`: user DB, Argon2id, lockout, bootstrap | `avic-security-core::identity` | NOT IMPLEMENTED |
| `auth.py`: session issue/expiry/idle/revoke/CSRF | `avic-security-core::session` | NOT IMPLEMENTED |
| `auth.py`: TOTP enrollment/verify, recovery, break-glass | `avic-security-core::mfa` | NOT IMPLEMENTED |
| `secret_store.py`: AES-256-GCM, AAD, key file permissions and rotation | `avic-security-core::secret_store` | NOT IMPLEMENTED |
| `gateway.py`: authentication → RBAC → CSRF → action → audit | `avic-security-core::gateway` | NOT IMPLEMENTED |
| `audit/service.py`: append-only SHA-256 hash chain and idempotency | `avic-security-core::audit` | NOT IMPLEMENTED |
| `fastapi_adapter.py`: Origin, HTTPS, cookies, rate limits, headers, route coverage | Rust Host HTTP security middleware | PARTIAL: principal injection + loopback-only listener only |
| `edition_policy.py`: signed license features + RBAC capability | Rust license/security integration | NOT IMPLEMENTED |

## Обязательные поведенческие инварианты

1. Bootstrap администратора выполняется один раз и необратимо закрывается после создания первой учётной записи.
2. Пароли хешируются Argon2id; отсутствующий Argon2 provider не допускает downgrade.
3. Неизвестный пользователь и неверный пароль не раскрывают факт существования учётной записи; lockout сохраняется до возврата ошибки.
4. Сессия хранит только хеши session token и CSRF token; абсолютный TTL, idle timeout, revoke и отключение пользователя проверяются при каждом запросе.
5. CSRF обязателен для mutating операций; SameSite/HttpOnly/Secure cookies, HTTPS, Origin allowlist и rate limits сохраняются.
6. TOTP-секрет никогда не хранится открытым текстом; применяется AES-256-GCM с user-specific AAD. Нет ключа или неверный ключ — MFA проверка завершается отказом.
7. Legacy plaintext MFA migration и key rotation — отдельные транзакционные операции; никаких автоматических fallback.
8. Recovery-коды одноразовые, хранятся только в виде хешей; выдача требует активной MFA-сессии и повторной проверки пароля + TOTP.
9. Break-glass доступ доступен только system administrator, требует пароль + одноразовый recovery code + причину, имеет ограниченный TTL, отзывает старые сессии и не расширяет RBAC.
10. Security Gateway выполняет authentication → scope RBAC → CSRF → action → audit. Отказ и ошибка также аудируются.
11. Audit hash chain защищает от незаметного изменения/удаления/перестановки записей; latest trusted hash должен архивироваться вне локальной БД.
12. Роль и resource grants читаются только из доверенного хранилища; клиентские role/permission/project headers не являются источником полномочий.

## Несовпадение текущего API с полной RBAC-моделью

`EngineeringPrincipal` в текущем `avic-engineering-api` пока содержит только `project_ids` и route scopes. Python RBAC различает Installation, Project и Station. Нельзя сводить station grant к project-wide grant: это расширило бы полномочия пользователя.

Перед подключением `avic-security-core` к Host необходимо:
- добавить в API principal явные installation/project/station grants;
- для Runtime и Driver detail routes проверять доступ к указанному Station, а не только к Project;
- для общих Tree children/search/breadcrumbs либо фильтровать результаты до разрешённых Station, либо требовать project-level grant; не возвращать соседние Station по одному station grant;
- добавить negative tests на cross-project и cross-station доступ для каждой route family.
## Текущая реализация

- `avic-security-core::rbac` портирует Python Scope, Principal, Grant, role permission catalog и AuthorizationService.
- `avic-engineering-host` принимает только доверенный `EngineeringAuthenticator`; конкретный Rust session provider ещё не реализован.
- Host слушает loopback; удалённый доступ требует TLS reverse proxy. Это ограничение не заменяет полноценную HTTP security middleware.
- Нельзя объявлять Python security удалённым до завершения всех Rust parity tests и переключения Workbench/API на Rust Security Gateway.

## Acceptance gate

- Портировать каждый Python test case в Rust; добавлять negative/fault-injection/concurrency cases.
- Проверить Windows и Linux, SQLite WAL locking, concurrent login/lockout/recovery use, key-file ACL/permissions и crash-safe migrations.
- Выполнить migration rehearsal на копии security DB; проверить rollback и сохранность MFA ciphertext.
- Сравнить principal permissions/scopes для каждой роли и набора grants между Python и Rust.
- Только после parity и migration acceptance перевести Workbench Host на Rust Security provider и удалить Python security adapter.