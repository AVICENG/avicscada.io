# AVIC Security Store (Rust)

## Назначение

Постоянное хранилище identity/session и MFA для Rust HTTP Host. Это миграционный компонент; он не является завершённой системой безопасности и не разрешает удалять Python SecurityManager до прохождения всех cutover gates.

## Реализовано в текущем срезе

- SQLite с WAL, foreign keys и busy timeout 10 секунд.
- Совместимые таблицы users, roles, grants, sessions, meta и recovery; добавление отсутствующих legacy break-glass columns без удаления строк.
- Argon2id v19 с параметрами совместимости: time=3, memory=65536 KiB, parallelism=2.
- Политика пароля 12–1024 символа, строчные/прописные/цифры.
- Одноразовый bootstrap system_administrator; dummy Argon2 path для неизвестного пользователя; lockout после 5 неудачных попыток на 15 минут.
- Opaque session/CSRF tokens; в SQLite хранятся только SHA-256 digests; absolute TTL 8 часов, idle timeout 30 минут.
- Отзыв сессии/всех сессий, блокировка учётной записи и отзыв сессий при смене пароля.
- Legacy + AVIC role-template expansion и независимые Installation/Project/Station grants.
- AES-256-GCM SecretStore v1 с совместимым Python envelope: AVICSEC + version + 12-byte nonce + ciphertext/tag, padded Base64URL, AAD AVIC-SecretStore-v1:<context>.
- TOTP RFC 6238: 6 цифр, шаг 30 секунд, окно ±1; pending enrollment блокирует вход до подтверждения.
- Явная транзакционная миграция legacy plaintext/pending TOTP values; atomic key rotation для всех активных и pending MFA секретов.
- Recovery codes выдаются только из MFA-сессии после повторной проверки пароля и TOTP; в БД хранятся только SHA-256 digests, применение одноразовое.
- PersistentSessionVerifier подключает постоянное хранилище к Rust HTTP Host; CSRF сравнивается по digest в constant-time.

## Границы и ограничения

- Login/logout HTTP routes, безопасная выдача/очистка cookie и browser MFA enrollment API ещё не реализованы.
- Windows key protection provider (DPAPI/ACL provisioning) ещё не реализован: from_key_file и generate_key_file на Windows fail closed. На POSIX файл требует owner-only permissions 0600. Для Windows нужен OS-protected provider, который подаст ключ через SecretStore::from_key.
- Break-glass flow и audit persistence не реализованы; recovery-code use пока не имеет подключённого security audit sink.
- Role/grant administration APIs и исчерпывающая RBAC matrix validation остаются открытыми.
- Полная миграция Python SQLite с backup, reconciliation, operator notice и rollback ещё не выполнена.
- Не считать компонент production-accepted до Linux/Windows CI, проверки PHC hashes на реальных legacy fixtures, Windows key protection, security review и полного cutover rehearsal.

## Проверки

CI в .github/workflows/rust-supervisor-ci.yml запускает для Ubuntu и Windows rustfmt, cargo test и Clippy. Статус TESTED определяется только результатом CI на актуальном HEAD.
