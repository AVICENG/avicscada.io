# AVIC SNMP C Worker — проект реализации DEV323

Дата: 29.11.2026  
Статус: design baseline; код Worker ещё не реализован.  
Целевые платформы: Windows x64 и Linux x64; ARM64 — после подтверждения toolchain и runtime acceptance.

## 1. Архитектурное место

SNMP — независимый нативный C Worker, запускаемый и контролируемый исключительно Rust System Supervisor.

```
Python AVIC Core / Driver Manager
       |  avic.driver.ipc v1
       v
Rust System Supervisor
       |
       +-- SNMP C Worker (isolated process)
                 |
                 +-- SNMP agent(s), UDP transport
```

- Worker реализует SNMP wire protocol и работу с агентами.
- Supervisor владеет процессом, stdin/stdout/stderr, IPC, watchdog, deadlines, restart и fencing.
- Python Core владеет проектом, станцией, устройствами, точками, Device Identity, Point Runtime, quality, alarms, Historian, RBAC, SecretStore и инженерной конфигурацией.
- Worker не запускает дочерние процессы, не управляет другими Worker и не содержит Python fallback.
- Worker не интерпретирует AVIC-проект, FBD, тревоги или историю.

## 2. Библиотека протокола и Windows

Базовая зависимость — upstream Net-SNMP **5.9.5.2**, annotated tag `v5.9.5.2`, source commit `319bbd0bb36547992c0e1302fef278c6f49d0c80` (репозиторий `https://github.com/net-snmp/net-snmp`). Не использовать 5.9.4: upstream 5.9.5 содержит security fixes, включая исправление критической обработки специально сформированного TRAP (CVE-2025-68615), а 5.9.5.2 содержит дополнительные build fixes.

Upstream предоставляет Windows build path для MSVC и MinGW; для AVIC целевой Windows toolchain — UCRT64/MinGW, согласованный с существующими C Worker CI jobs. SNMPv3 USM authPriv должен быть включён и подтверждён реальным compile/link + capability test с OpenSSL. Случайные preinstalled binaries запрещены.

**Dependency verification gate:** GitHub API возвращает для annotated tag `v5.9.5.2` подпись с `verification.reason=unknown_key`; это не является подтверждением доверия ключу. До production pin CI/maintainer должны проверить upstream PGP signature по доверенному fingerprint из независимого upstream канала. Commit SHA фиксируется независимо от mutable branch/tag. Лицензии, NOTICE/SBOM, build flags и версии OpenSSL также должны быть зафиксированы.

**Gate до реализации Worker:** воспроизводимо собрать именно этот source commit на Linux и Windows 2025, проверить наличие USM authPriv и прогнать одинаковый dependency smoke test на обеих платформах. До зелёной матрицы Worker implementation не получает статус IMPLEMENTED/TESTED.

## 3. Протоколы и функции

### Milestone A — базовый read-only SNMP

- SNMPv1 и SNMPv2c — только при явном выборе в конфигурации.
- SNMPv3 USM — предпочтительный режим; authPriv, authNoPriv и noAuthNoPriv только по явному профилю безопасности.
- GET, GETNEXT, GETBULK.
- WALK с ограничением глубины/числа varbinds, размера ответа и общего deadline.
- Scalar и table reads, batch requests, OID numeric form.
- Строгая обработка ASN.1/BER types, exceptions и error-status.
- Device identity probes: sysObjectID.0, sysDescr.0, sysName.0, sysUpTime.0, sysServices.0; vendor/model/source/confidence разрешает общий AVIC Device Identity Resolver, не сам Worker догадками.

### Milestone B — notifications и MIB

- Отдельная явно включаемая роль notification receiver: TRAP и INFORM.
- Listen address/port задаются конфигурацией; bind к UDP/162 требует отдельного разрешения и не должен молча повышать привилегии.
- MIB catalog/browser: импорт проверенных MIB, symbolic OID lookup, описание типов и таблиц. Числовой OID остаётся каноническим идентификатором wire request.
- Trap-to-event mapping и audit на стороне Core.

### Milestone C — расширение

- Дополнительные transport/security profiles только после threat model и тестов.
- SNMP SET не включается в Milestone A. Если понадобится, это отдельная capability с RBAC, подтверждением, аудитом, проверкой допустимого типа/диапазона и запретом небезопасного повторного воспроизведения после reconnect.

## 4. Безопасность и секреты

- Community strings (v1/v2c), SNMPv3 auth passphrase и privacy passphrase — секреты. Никаких секретов в argv, environment, manifest, stdout/stderr, crash dump или диагностических tail.
- Секреты выдаются через согласованный защищённый локальный IPC/secret handoff из AVIC SecretStore; не передаются в launch args.
- Предпочтение SNMPv3 authPriv. Поддерживаемые алгоритмы объявляются фактическими capabilities Worker; слабые/устаревшие алгоритмы не выбираются автоматически.
- Запуск только из проверенного immutable package; package signature проверяет Driver Manager, executable digest — Supervisor.
- UDP target allowlist, ограничение частоты запросов, параллелизма, retries, max repetitions и response bytes.
- Discovery по умолчанию не сканирует произвольные подсети: разрешённые CIDR/targets и скорость задаются инженером, операции read-only.
- Fail-closed при несовместимом IPC, некорректном BER, ошибке auth/privacy или превышении лимита.

## 5. IPC и данные

- Только единый `avic.driver.ipc v1`; отдельного SNMP транспорта или launcher не создавать.
- Обязательные поля envelope, sequence, correlation_id, worker identity, scope, supervisor epoch и generation должны соответствовать общей схеме SDK.
- Supervisor проверяет транспортную оболочку и fencing; SNMP Worker — SNMP PDU и ASN.1 BER.
- Ответы передают numeric OID, ASN.1 type, типизированное значение, protocol error/exception, request timing и diagnostic code.
- Core сопоставляет OID с точкой, выполняет общую identity resolution, нормализацию, качество, timestamp и Point Runtime.
- Timeout/noSuchObject/noSuchInstance/endOfMibView/auth failure не превращаются в GOOD и не заменяются устаревшим значением без отдельной quality policy.

## 6. Независимость и отказоустойчивость

- Каждый экземпляр SNMP driver — отдельный Worker process с независимой containment boundary.
- Недоступность одного SNMP агента не перезапускает Worker и не влияет на другие адреса/протоколы.
- Ошибка процесса SNMP не останавливает BACnet, Modbus, KNX или Core.
- Ошибка отдельной сессии/target отображается на соответствующие точки, не обрушая весь экземпляр драйвера.
- После restart generation/epoch меняются; поздние ответы старой сессии отвергаются.
- Не повторять автоматически команды записи; в Milestone A запись вообще отсутствует.

## 7. Acceptance matrix

Обязательные Linux + Windows tests:

1. Build/link выбранного Net-SNMP и проверка версии/хэша dependency.
2. SNMPv1/v2c GET/GETNEXT/GETBULK/WALK против локального тестового агента.
3. SNMPv3 discovery/engine time, authNoPriv, authPriv и неверные credentials.
4. ASN.1 типов: INTEGER, OCTET STRING, OBJECT IDENTIFIER, Counter32/64, Gauge32, TimeTicks, IpAddress, Opaque, exceptions.
5. Malformed BER, oversized packet, truncated response, duplicate OID, endOfMibView.
6. Timeout, loss/reorder/duplicate UDP responses, retry budget, cancellation.
7. Batch reads, walk limits, rate limit, queue backpressure.
8. Секреты не попадают в argv/env/logs/crash diagnostics.
9. Один агент недоступен — другие агенты и другие Worker продолжают работать.
10. Supervisor crash/restart, stale generation, Worker crash, orphan process absence.
11. 24h/72h soak и performance baseline: p50/p95/p99, requests/s, varbinds/s, CPU, RSS, packet loss.
12. Приёмка на реальном оборудовании разных производителей до объявления production-ready.

## 8. Definition of Done

SNMP не получает зелёный статус по факту сборки. Нужны код, unit + integration + fault-injection tests, Windows/Linux CI, документация эксплуатации, security review, hardware acceptance и измеренный performance baseline. Пока это design baseline, не реализованный драйвер.
