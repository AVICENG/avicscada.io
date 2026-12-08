# Миграция AVIC Security из Python в Rust

## Источник поведения

Текущий источник функционального поведения — `avic_core/security` и тесты `test_security_manager.py`, `test_security_gateway.py`, `test_security_fastapi_adapter.py`, `test_secret_store.py`, `test_mfa_secret_encryption.py`, `test_security_recovery_breakglass.py`. Rust-реализация должна сохранять семантику, а не только имена API.

## Поэтапная карта

| Python-компонент | Целевая Rust-часть | Состояние |
|---|---|---|
| `rbac.py`: Principal, Scope, AuthorizationService | `avic-security-core::rbac` | IMPLEMENTED, CI pending |
| `auth.py`: role permission catalog | `avic-security-core::rbac::role_permissions` | IMPLEMENTED, parity tests authored |
| `auth.py`: password policy and Argon2id hashing | `avic-security-core::identity` | PARTIAL: policy + PHC hash/verify; exact Python profile t=3, m=65536 KiB, p=2; user persistence, lockout, bootstrap and session lifecycle remain open |
| `auth.py`: session issue/expiry/idle/revoke/CSRF | `avic-security-core::session` | NOT IMPLEMENTED |
| `auth.py`: TOTP enrollment/verify, recovery, break-glass | `avic-security-core::mfa` | NOT IMPLEMENTED |
| `secret_store.py`: AES-256-GCM, AAD, key file permissions and rotation | `avic-security-core::secret_store` | NOT IMPLEMENTED |
| `gateway.py`: authentication → RBAC → CSRF → action → audit | `avic-security-core::gateway` | NOT IMPLEMENTED |
| `audit/service.py`: append-only SHA-256 hash chain and idempotency | `avic-security-core::audit::AuditChain` + Engineering Host middleware | PARTIAL: durable chain and HTTP authentication/request audit are wired into the local Host; external trusted-head anchoring, remote archive and SQLite migration remain open |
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

## API RBAC: текущая граница

- `EngineeringPrincipal` хранит Installation, Project и точные пары (Project ID, Station ID).
- Станционный grant не повышается до Project/Installation grant.
- Runtime и Driver detail routes проверяют конкретную пару Project + Station.
- Общие Tree children/search/breadcrumbs требуют Project grant; station-only identity не получает обзор соседних станций.
- Route scopes выводятся из permissions доверенного Security Core principal; authentication middleware не подменяет route authorization.
- Добавлены negative tests на cross-project/cross-station и отсутствие project expansion. CI ещё ожидает выполнения.
## Текущая реализация

- `avic-security-core::rbac` портирует Python Scope, Principal, Grant и role permission catalog с более строгой проверкой exact Station scope.
- `avic-security-core::identity` реализует password policy (12–1024 Unicode characters, lowercase/uppercase/digit) и Argon2id PHC hash/verify с параметрами, совпадающими с Python SecurityManager: t=3, m=65536 KiB, p=2. Импортированные PHC hashes ограничены сверху этим verification budget; неизвестные алгоритмы и небезопасные параметры отклоняются.
- `avic-security-core::audit::AuditChain` — durable JSONL-журнал: SHA-256 chain, exclusive file lock, fsync, idempotency key, fail-closed verification и API для сравнения с внешним trusted head.
- `avic-engineering-host` открывает журнал в `<store_root>/audit/engineering-host.jsonl` до запуска HTTP listener и проверяет цепочку при старте. Ошибка открытия/проверки блокирует запуск.
- Host middleware записывает успешную аутентификацию, отказ/недоступность аутентификатора и завершение API-запроса с HTTP status. Если запись аудита недоступна, запрос не допускается либо Host возвращает 503.
- Журнал пока локальный: API сравнения с внешним trusted head реализован, но отдельное защищённое хранилище/remote anchor и процедура периодической фиксации head ещё не подключены.
- Audit JSON canonicalization использует UTF-8, sorted keys и compact JSON для соответствия Python canonical payload. Полная cross-language golden-vector проверка ещё требуется.
- Внешнее хранение trusted head обязательно для обнаружения удаления/усечения последнего хвоста; локальная цепочка сама по себе этого не гарантирует.
- Rust AuditChain подключён к Engineering Host, но ещё не покрывает события Supervisor/Station Runtime, команды управления, изменения конфигурации и действия операторов на уровне доменных сервисов.
- Remote archive/trusted-head anchor и импорт существующих SQLite `audit_events` не реализованы. До этого локальная цепочка обнаруживает изменение/перестановку/повреждение, но удаление корректного последнего хвоста требует внешнего сохранённого head.
- `avic-engineering-host` принимает только доверенный `EngineeringAuthenticator`; конкретный Rust session provider ещё не реализован.
- Host слушает loopback; удалённый доступ требует TLS reverse proxy. Полноценные HTTPS/Origin/cookie/CSRF/rate-limit middleware ещё не реализованы.
- Нельзя объявлять Python security/audit удалёнными до завершения parity tests, migration rehearsal и переключения Workbench/API на Rust Security Gateway.

## Acceptance gate

- Портировать каждый Python test case в Rust; добавлять negative/fault-injection/concurrency cases.
- Проверить Windows и Linux, SQLite WAL locking, concurrent login/lockout/recovery use, key-file ACL/permissions и crash-safe migrations.
- Выполнить migration rehearsal на копии security DB; проверить rollback и сохранность MFA ciphertext.
- Сравнить principal permissions/scopes для каждой роли и набора grants между Python и Rust.
- Только после parity и migration acceptance перевести Workbench Host на Rust Security provider и удалить Python security adapter.