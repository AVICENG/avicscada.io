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

1. Исправить Windows IdentityStore migration failure; завершить Windows DACL и Linux filesystem acceptance.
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