# ADR: Пользователи, роли и публикация страниц AVIC

- Статус: PROPOSED — архитектурное решение; реализация и acceptance выполняются отдельными PR.
- Область: Rust HTTP Host, Identity/Access services, HTML5 Workbench, Graphics/Pages, Publication Gateway, Audit.
- Связанные решения: ADR_HTML5_RUST_PYTHON_RETIREMENT_RU.md, ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md, ARCHITECTURE_CHANGE_GATE_RU.md.

## 1. Цель

AVIC должен поддерживать полноценное разделение инженерного доступа и доступа к опубликованным страницам. Инженерный Workbench, runtime pages, внешние/внутренние dashboards и операторские экраны используют общую серверную модель identity, roles, permissions, sessions и audit, но разные минимальные наборы прав.

Публикация страницы не означает публикацию всего проекта, инженерного дерева, конфигурации драйверов, FBD source, секретов или административного API.

## 2. Владение и границы

- Rust HTTP Host является единственной точкой входа и enforcement point для authentication, session validation, CSRF, authorization, rate limits и audit.
- Rust Identity/Access services владеют users, groups, roles, permission assignments, sessions и policy evaluation.
- HTML Workbench только отображает доступные операции и запрашивает их через typed Rust APIs; скрытие кнопки не является контролем доступа.
- Published Page Gateway выдаёт только явно опубликованные ресурсы и разрешённые bindings.
- Station Runtime остаётся владельцем point values, quality и command execution. Страница не обращается к C Worker или runtime memory напрямую.

## 3. Пользователи и роли

Модель включает:
- пользователей с устойчивым user_id, display name, enabled/disabled state и credential lifecycle;
- группы и членство;
- роли как именованные наборы разрешений;
- scoped assignments на instance, project, station, network, page, resource или отдельные операции;
- системные роли с минимальными полномочиями и настраиваемые роли;
- сервисные identities для ограниченных интеграций, отдельно от интерактивных пользователей.

Примеры разделения ролей: System Administrator, Engineer, Operator, Viewer, Publisher и Auditor. Это примеры начального набора, а не зашитый закрытый перечень. Администратор может создавать роли на основе атомарных permissions, но не может выдать capability, которой нет в системе.

Разрешения разделяются как минимум на view, edit, publish, operate/command, acknowledge alarms, manage users, manage security, manage drivers и administer system. Read и command — разные права. Права наследуются только по явно заданным правилам scope; неявное повышение от доступа к странице к доступу к проекту запрещено.

## 4. Authentication и session security

- Пароли хранятся только в виде стойких salted password hashes с поддерживаемыми параметрами и планом rehash.
- Секреты, credentials и signing keys хранятся в Rust SecretStore, не в HTML, page definitions, logs или обычных project exports.
- Sessions имеют случайный идентификатор, серверную проверку, expiry, revocation и rotation после login/privilege changes.
- Cookie policy: HttpOnly, Secure при HTTPS, подходящий SameSite; CSRF защита обязательна для изменяющих запросов.
- Login, logout, password reset/change, session revocation и role changes аудируются.
- Rate limiting, lockout/throttling и безопасные recovery procedures обязательны.
- MFA поддерживается как расширяемый механизм политики; его наличие/обязательность зависит от конфигурации и не должно заявляться до реализации.
- Никаких постоянных master/backdoor credentials. Break-glass — отдельный ограниченный, аудируемый recovery flow.
- Публичные read-only страницы могут иметь анонимный режим только при явном publish policy. Анонимный доступ не получает инженерную session.

## 5. Публикация страниц

Страница проходит draft → validate → publish → unpublish/archive. Published revision неизменяема; последующие изменения редактора не влияют на опубликованную версию до повторной публикации.

Публикация фиксирует:
- Page ID и immutable Revision ID;
- Project/Station scope и dependency/resource versions;
- разрешённые data bindings и presentation assets;
- access policy: private, authenticated users, selected groups/roles или explicitly public;
- разрешённые read capabilities и отдельно разрешённые command capabilities;
- cache policy, expiration/revocation behavior и audit metadata.

Публикуется только выбранная страница и её разрешённые зависимости. Запрещено автоматически раскрывать соседние страницы, дерево, инженерные метаданные, адреса устройств, driver config, credentials, FBD source или административные API.

Public page — отдельная ограниченная surface. Она не использует Workbench session и не получает права редактора. Необходимы отдельные URL/route namespace, policy check на каждый запрос и возможность немедленно отозвать публикацию. Нельзя полагаться на секретность URL как на авторизацию.

## 6. Data bindings и команды опубликованных страниц

По умолчанию published pages read-only. Каждая binding декларативна, типизирована и проверяется при публикации:
- canonical Point ID;
- разрешённые операции read/subscribe;
- quality/timestamp visibility;
- минимально необходимые metadata;
- permission scope и policy version.

Команды из страницы запрещены по умолчанию. Если операторский сценарий требует управления, publisher явно включает конкретные command bindings и назначает требуемые роли. Все команды идут через Rust Command Engine и проверяют Authority/Lease, arbitration/fencing, generation, quality и interlocks. Published page не может обходить Command Engine или передавать raw protocol payloads.

Command ACK отдельно от физического readback. UI показывает качество/возраст данных и различает pending, accepted, rejected, timed out и confirmed-by-readback states.

## 7. Защита web surface

- Same-origin через Rust Host; HTTPS для сетевого доступа.
- CSP, строгая sanitization пользовательского контента и SVG, защита от XSS/CSRF/clickjacking и MIME confusion.
- Никаких произвольных scripts в page definitions или bindings.
- Rate limits и bounded subscriptions для публичных/операторских страниц.
- Разделение tenant/project/station scope, защита от IDOR и enumeration.
- Cache isolation: приватные данные не попадают в shared/public caches; cache invalidation при revoke/unpublish.
- Audit фиксирует publish/unpublish, policy changes, login, denied access и operator commands.
- Сбой identity/policy service fail-closed для защищённых страниц и команд; уже открытая страница не должна сохранять привилегии после истечения/revocation session.
- Минимальный публичный payload: только нужные значения и presentation data.

## 8. Эксплуатация и тесты

Обязательные проверки:
- anonymous/public, authenticated, group/role and private page access matrix;
- page ID/revision tampering, IDOR, scope escalation and revoked sessions;
- login/logout, expiry, rotation, CSRF, cookie flags, brute-force throttling;
- publish immutable revision, edit without republish, rollback and unpublish/revoke;
- only explicitly bound points/resources exposed; no project tree or secrets leakage;
- read-only default and explicit command grant path through Command Engine;
- stale/poor quality, timeout, interlock, lease expiry and physical readback behavior;
- audit completeness and fail-closed behavior;
- XSS/SVG/script injection, CSP, cache isolation and rate limiting;
- Windows/Linux deployment and HTTPS reverse-proxy/host configuration where supported.

## 9. Статус

SPECIFIED: требования этого ADR.
IMPLEMENTED / TESTED / ACCEPTED: не заявляются этим документом. User/Role/Policy services, publication gateway, revision store, binding validator, secure sessions and E2E access matrix требуют реализации и проверок. Ни одна страница не считается безопасно опубликованной только потому, что её URL открывается.
