# AVIC — обязательный security baseline по Niagara 5

Документ является приложением к единой матрице docs/MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md. Это не отдельная система процентов: все показатели остаются в единой master-матрице.

## Эталон Niagara 5

Официальная временная шкала Tridium для Niagara 5 указывает Java 25, обязательную подпись software modules и program code, удалённый доступ к Niagara через Workbench и Remote Software Management. FAQ Tridium уточняет, что модуль должен иметь действительную подпись для загрузки; модули N4 требуют адаптации к N5.

Niagara Remote — отдельный сервис. Для него Tridium документирует MFA, station-level fine-grained RBAC, TLS 1.2+, HTTPS/WebSocket на 443 и исходящее соединение станции. Эти свойства нельзя автоматически приписывать каждому локальному listener Niagara.

Материалы Niagara Summit 2026 указывают направление TLS-only, least-privilege RBAC, provisioning templates, signed modules и validated program objects. Это reference направления развития, а не доказательство одинаковых defaults во всех конфигурациях N5.

Источники:
- https://www.tridium.com/us/en/Learn/about-us/niagara-timeline
- https://pages1.tridium.com/rs/808-SGM-271/images/N5-FAQ.pdf
- https://www.tridium.com/us/en/Products/niagara-cloud-suite/niagara-remote
- https://www.tridium.com/content/dam/tridium/en/documents/niagara-summit-2026/application/tri-niagara-summit-2026-session-nth1.pdf
- https://www.tridium.com/content/tridium/language-masters/en/Products/niagara-cyber-defense.html

## Обязательные строки соответствия AVIC

| ID | Контроль Niagara 5 | Обязательное поведение AVIC и критерий приёмки | Подтверждённый статус AVIC |
|---|---|---|---|
| SEC-01 | Secure-by-default transport | HTTPS для всех non-loopback listeners; запрет downgrade; WSS для live browser channels; положительные и отрицательные TLS handshake tests | HTTPS-only Host есть в Draft PR #257; production lifecycle не принят |
| SEC-02 | PKI / certificate lifecycle | Инвентарь сертификатов, проверка chain/SAN/hostname, expiry alerts, renewal, revocation, rotation, защищённый private key, безопасная reload | Есть только metadata/lifecycle primitives в Draft; полный PKI не готов |
| SEC-03 | MFA / remote access | MFA для удалённого доступа, station-scoped authorization, session revocation, audit; отдельная политика local и remote | Полный AVIC flow не подтверждён |
| SEC-04 | Least-privilege RBAC | Серверная проверка ролей и scopes на installation/project/station/network/device/point/page/command; deny-by-default | Начальные primitives; полное enforcement не подтверждено |
| SEC-05 | Identity lifecycle | Users/groups, password policy, lockout/rate limit, expiry/revoke sessions, credential recovery, optional external IdP | Argon2id и token digest есть в рабочих изменениях; полный lifecycle не принят |
| SEC-06 | Signed modules and program objects | Подпись и проверка драйверов, модулей, FBD/program artifacts и обновлений до загрузки/исполнения; signer trust, timestamp, revocation, rollback policy | Production signing pipeline не подтверждён |
| SEC-07 | Platform integrity | Secure Boot на поддерживаемом оборудовании; подписанная firmware/update chain; проверка целостности старта | Не подтверждено |
| SEC-08 | Security audit log | Неизменяемый или tamper-evident журнал login, failures, role/config changes, command approval/dispatch/ACK/readback, licensing, updates, recovery | Полный audit service не подтверждён |
| SEC-09 | Security dashboard | Общий статус сертификатов, insecure listeners, unsigned artifacts, stale stations, failed updates и policy drift с переходом к проблемному узлу | Не подтверждено |
| SEC-10 | Provisioning templates | Версионированные station templates, повторяемая secure provisioning, drift detection и compliance report | Не подтверждено |
| SEC-11 | Data at rest | AES-256-GCM с AAD; OS-backed keys; installation binding; rotation; encrypted backups и проверяемое восстановление ключей | SecretStore/IdentityStore реализуются в рабочих ветках; durable key lifecycle не завершён |
| SEC-12 | Windows filesystem security | Handle-based owner/DACL validation; защита DB/lock/backup/temp/parent directory; запрет broad principals и reparse substitution | Windows DACL не завершён; migration CI failure открыт |
| SEC-13 | Linux filesystem security | O_NOFOLLOW, owner/mode checks, безопасный directory traversal, atomic replace, crash recovery, systemd credentials/TPM deployment tests | Есть отдельные primitives; полный lifecycle не принят |
| SEC-14 | Network segmentation | Разделение Engineering, Supervisor, Runtime, Workers и field networks; allowlists; запрет browser-to-worker privileged path | Архитектурное требование, deployment acceptance отсутствует |
| SEC-15 | Command authority | Любая команда проходит identity/scope, SRC, Authority, Priority, Lease, Fencing и Generation; отдельные sent/ACK/readback/physical-state статусы | Архитектура задана; полный production acceptance отсутствует |
| SEC-16 | Worker isolation | Rust Supervisor — единственный process/port owner; C workers least privilege, resource limits, authenticated IPC, generation fencing, no control-plane bypass | Частичные контракты; полная acceptance на Windows/Linux отсутствует |
| SEC-17 | Backup / recovery | Шифрование и целостность backup, защищённая копия ключей, restore drills, rollback protection, disaster recovery и audit | Полный проверенный сервис не подтверждён |
| SEC-18 | Vulnerability / update lifecycle | Поддерживаемые версии, signed updates, dependency inventory, advisories, patch/rollback workflow, incident response | Эксплуатационный процесс не подтверждён |
| SEC-19 | Time integrity | Контролируемый time source, drift monitoring, достоверные audit timestamps; BACnet clock sync только с явным разрешением | Time Manager — target; полная реализация не подтверждена |
| SEC-20 | PC / controller parity | Одинаковые identity, RBAC, command authorization, artifact signing и audit на PC и embedded controller | Архитектурное требование; parity tests отсутствуют |

## Инвариант безопасной команды

1. Пользователь или доверенная автоматизация формирует запрос.
2. Rust проверяет identity, role, scope, object state и license entitlement.
3. Command Engine определяет SRC, Authority, Priority и Lease.
4. Fencing и Generation отклоняют устаревшие полномочия и команды.
5. Rust Station Runtime разрешает dispatch назначенному C Worker.
6. Worker сообщает протокольный результат; Runtime отдельно получает readback, если протокол/устройство это поддерживает.
7. Audit фиксирует инициатора, решение, target, dispatch, ACK, readback, quality и итоговое состояние.

Запись команды в сокет или протокольный ACK сами по себе не доказывают, что физическое оборудование достигло заданного состояния. Аварийные overrides должны быть явными, ограниченными по времени, role-restricted и аудируемыми. Постоянный master/developer backdoor запрещён.

## Очерёдность закрытия

1. Windows IdentityStore migration correction прошла exact-HEAD CI `ff04cc055a413dd3a747239b91e2ff7b3bfb7a1b` (Native Core: Windows + Ubuntu PASS, 2026-12-12). Это закрывает только конкретный migration regression. Следующий шаг — завершить Windows DACL и Linux filesystem acceptance.
2. Завершить durable OS-backed key provisioning, rotation, backup и recovery; привязать ключи к installation identity.
3. Завершить TLS trust/hostname/SAN validation, certificate lifecycle, WSS и handshake tests.
4. Завершить login/session lifecycle, MFA policy, lockout, revocation, CSRF и server-side RBAC enforcement.
5. Внедрить подпись и проверку драйверов, модулей, FBD/program artifacts и обновлений до исполнения.
6. Реализовать tamper-evident audit и Security Posture Dashboard.
7. Интегрировать Command Engine authority controls и доказать отсутствие worker bypass.
8. Добавить hardening/provisioning templates, network zones, backup/restore drills и vulnerability response.
9. Провести exact-HEAD Linux/Windows CI, integration/fault-injection, threat-model review и независимый penetration test.

## Правила оценки

- Этот appendix расширяет существующие строки Security, Users, Platform, Backup и Deployment master-матрицы; второй readiness score не создаётся.
- Draft PR, design document и тестовый файл без успешного запуска не повышают readiness main.
- F повышается только по реализации в оцениваемой ветке; I — только по проверенному межслойному пути; A — только по успешным тестам exact HEAD на заявленных ОС.
- Критические fail-open пути, plaintext downgrade, unsigned executable artifacts, worker authority bypass, незашищённые ключи или небезопасное восстановление блокируют security acceptance.
- Архитектура AVIC: C protocol workers → Rust authority/runtime/security → HTML5/JavaScript UI. Python исключён из продукта, runtime, UI, tests, CI и tooling.

## Обязательная Niagara 5 сверка для КАЖДОГО изменения AVIC

Перед проектированием, изменением кода, API, UI, протокола, безопасности, лицензирования или runtime команда обязана пройти review по соответствующим областям master-матрицы (всем 15 областям, если изменение затрагивает общую архитектуру):

1. **Workbench / Engineering UX:** сравнить навигацию, структуру компонентов, инспектор, редакторы, контекстные меню, поиск, локализацию и доступность. Сохранить целевой AVIC HTML5/JavaScript UX; не переносить старую Python UI.
2. **Project / Station:** проверить модель проекта и станции, lifecycle, конфигурацию, backup/restore и переносимость PC/controller.
3. **Network / Drivers:** сравнить discovery, импорт, адресацию, device manager, диагностику, retry/timeout, quality и protocol-specific behavior; драйверный I/O реализуется в C workers.
4. **Devices / Points:** проверить каноническую модель устройств/точек, facets, units, tags, status, commands, readback и видимость в Engineering Tree.
5. **FBD / Logic:** сравнить типы блоков, типизацию, wires, validation, execution order, scheduling, fault handling и versioned artifacts; compiler/runtime принадлежат Rust.
6. **Graphics / Pages:** проверить reusable symbols, bindings, dynamic states, navigation, alarm overlays, responsive rendering и работу на PC/JACE.
7. **Alarms / Events:** проверить lifecycle, priorities, acknowledgment, shelving/suppression, routing, audit и operator workflows.
8. **History / Trends / Reports:** проверить sampling, persistence, retention, time ranges, quality, aggregation, export и trend interaction.
9. **Schedules / Automation:** проверить calendars, exceptions, timezone/DST, priority, command ownership, fail-safe и ручной override.
10. **Users / Roles:** проверить users/groups, least privilege, resource-level scopes, session lifecycle, remote access и operator/admin разделение.
11. **Security / Certificates:** проверить TLS/PKI, MFA, CSRF, RBAC, signed artifacts, key storage, audit, dashboard и отсутствие downgrade/bypass.
12. **Licensing:** проверить Host-ID binding, signed offline entitlement, point accounting, expiry/grace/revocation и поведение при потере связи.
13. **Platform / Software:** проверить install/upgrade, signed packages, compatibility, rollback, service lifecycle и software inventory.
14. **Backup / Diagnostics:** проверить backup consistency, restore drill, logs, health, resource monitoring, support bundle и диагностику field devices.
15. **Deployment / Redundancy / Remote:** проверить provisioning, staged rollout, version compatibility, fencing, failover, remote management и одинаковую модель безопасности на PC/JACE.

Для каждого затронутого пункта review фиксирует: (а) подтверждённое поведение Niagara 5 и источник; (б) целевое поведение AVIC; (в) архитектурный владелец Rust/C/HTML; (г) негативные сценарии и security boundary; (д) тесты Windows/Linux и, где нужно, controller; (е) точный commit и CI evidence. Если поведение Niagara 5 публично не подтверждено, помечать `REFERENCE NOT VERIFIED`, не додумывать.

**Gate:** изменение не принимается только потому, что оно компилируется. Оно должно пройти функциональную сверку, сохранить границы C → Rust → HTML5/JavaScript, не добавлять Python и не ломать ранее принятые Niagara-aligned функции. Readiness меняется только по правилам master-матрицы: код + реальная интеграция + успешный exact-HEAD acceptance; документы и Draft PR проценты main не повышают.

**Важно о Niagara 5:** отличать функции, уже указанные Tridium как Niagara 5, от направлений/планов из Summit 2026 и функций отдельного Niagara Remote. Не приписывать локальным Niagara listeners свойства отдельного удалённого сервиса. Для фактов использовать официальные материалы Tridium, указанные выше, и фиксировать версию/дату источника.


##  Текущая контрольная сверка — 2026-12-12

**Проверенный PR #257 HEAD:** `033a680ceb2c21c46b6cd6cea73b627523c64831`.

На этом точном HEAD завершились успешно все четыре workflow:
- AVIC Architecture Gate — PASS (`48963005449`);
- AVIC Rust Supervisor CI — PASS (`48963005399`), включая Rust runtime Linux/Windows, formatting, tests и Clippy;
- AVIC Native Core CI — PASS (`48963005441`), включая security core tests Linux/Windows, Rust tests и Clippy;
- AVIC Worker Data Plane SDK CI — PASS (`48963005426`), включая C codec Linux/Windows и ASan/UBSan.

**Ограничение результата:** зелёный Windows CI подтверждает сборку и прохождение имеющихся тестов, но не подтверждает production Windows DACL enforcement. В `identity_store.rs` production-конфигурация Windows намеренно возвращает fail-closed до реализации handle-based owner/SID и DACL проверки. Ветка `cfg(all(not(unix), test))` проверяет лишь обычный файл для тестовых fixtures и не является проверкой Windows ACL. Windows directory durability в production также остаётся fail-closed. Поэтому SEC-12 остаётся **OPEN / NOT ACCEPTED**, а PR #257 остаётся Draft. Готовность Security/IdentityStore не повышается.

### Уточнение Niagara reference

- Tridium Niagara 5 timeline прямо указывает обязательную подпись software modules и program code как свойство Niagara 5: https://www.tridium.com/us/en/Learn/about-us/niagara-timeline
- Tridium Niagara Cyber Defense описывает Security Audit Log и Security Dashboard, включая видимость сертификатов, небезопасных соединений и подписей модулей: https://www.tridium.com/content/tridium/language-masters/en/Products/niagara-cyber-defense.html
- Tridium Niagara 4 Hardening Guide (редакция 2025) документирует least-privilege roles, минимум Super Users и TLS-only настройки. Это полезный vendor hardening reference, но его нельзя выдавать за доказательство конкретной реализации Niagara 5: https://www.tridium.com/content/dam/tridium/en/documents/document-lists/niagara/tri-Niagara4-Hardening-Guide-en-2025.pdf

**Следующий release blocker:** реализовать Windows file creation/opening с restrictive security descriptor, handle-based owner/DACL validation, parent-directory protection, reparse-point defense и проверкой service SID; затем добавить негативные Windows tests под непривилегированной service identity и подтвердить crash/durability semantics. До этого Windows IdentityStore production не включать.
