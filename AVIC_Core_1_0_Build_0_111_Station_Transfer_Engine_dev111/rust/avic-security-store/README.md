# AVIC Security Store (Rust)

## Назначение

Постоянное хранилище identity/session для Rust HTTP Host. Это миграционный компонент; он не является завершённой системой управления безопасностью и не разрешает удалять Python SecurityManager до прохождения всех cutover gates.

## Реализовано в текущем срезе

- SQLite с WAL, foreign keys и busy timeout 10 секунд.
- Совместимые таблицы users, roles, grants, sessions, meta и recovery; при открытии добавляются отсутствующие legacy break-glass columns без удаления строк.
- Argon2id v19 с параметрами совместимости Python SecurityManager: time=3, memory=65536 KiB, parallelism=2.
- Политика пароля: 12–1024 символа, строчные/прописные/цифры.
- Одноразовый bootstrap system_administrator.
- Неизвестный пользователь проходит dummy Argon2 verification; ошибки не раскрывают наличие имени.
- Блокировка после пяти неудачных попыток на 15 минут (настраивается).
- Случайные URL-safe session/CSRF tokens; в SQLite хранятся только SHA-256 digest.
- Absolute TTL 8 часов и idle timeout 30 минут (настраиваются).
- Logout/revoke one, revoke all, disable-account revocation, password-change revocation.
- Legacy + AVIC role-template expansion; installation/project/station scopes выдаются независимо от ролей.
- PersistentSessionVerifier в HTTP Host использует этот store; CSRF проверяется по хешу в constant-time.

## Важные границы

- Login/logout HTTP routes и выдача/очистка Secure/HttpOnly/SameSite cookie ещё не реализованы.
- AES-256-GCM SecretStore, TOTP, pending MFA enrollment, recovery code lifecycle, break-glass и audit persistence ещё не портированы.
- Любая учётная запись с существующим mfa_secret закрыта ошибкой MfaMigrationRequired; обход MFA запрещён.
- Role CRUD и полный per-domain permission/scope matrix API ещё не реализованы.
- Полная миграция Python SQLite с резервной копией, сравнением данных и rollback ещё не выполнена.
- Не считать компонент production-accepted до успешных Linux/Windows CI, проверки совместимости PHC hashes на реальных legacy fixtures и security review.

## Проверки

CI добавлен в rust-supervisor-ci.yml для Ubuntu и Windows: rustfmt, cargo test и Clippy. Статус TESTED определяется только результатом CI на текущем HEAD, а не наличием тестов в исходниках.
