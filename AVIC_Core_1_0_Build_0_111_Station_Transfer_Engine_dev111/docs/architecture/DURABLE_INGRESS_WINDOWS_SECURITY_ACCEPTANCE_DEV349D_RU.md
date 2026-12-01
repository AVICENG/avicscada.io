# DEV349D — Windows WAL Security and Storage Acceptance

Дата: 01.12.2026  
Статус: acceptance contract / implementation not yet complete  
База: DEV349C / PR #98, exact base HEAD `cec9e86d405c7a1ca2f33dd284a283b0c2283af0`  
Владелец: Rust Station Runtime (runtime enforcement); Host Installer (provisioning)

## 1. Цель и запреты

Закрыть Windows security gap, который явно оставлен DEV349C: проверка DACL и service identity, безопасное provisioning WAL, race-resistant handle validation и отдельные storage failure acceptance.

Этот этап не меняет формат WAL, record codec, commit ordering, Worker Data Plane v1.0 ACK semantics, Point publication, Command Engine или deployment Generation. До прохождения всех acceptance Durable ACK запрещён; единственная действующая семантика Worker Data Plane v1.0 — `VOLATILE_ACCEPTED`.

## 2. Нормативное ownership

- WAL и его OS lock принадлежат одному Rust Station Runtime конкретной Station.
- Rust Supervisor управляет процессами/watchdog/fencing, но не открывает, не блокирует, не читает и не пишет WAL.
- C Workers не получают WAL path, file handle, filesystem ACL или commit-index authority.
- Python AVIC Core остаётся authoring/configuration plane; production persistence fallback запрещён.
- KNX/xknx остаётся изолированным Python Adapter Host profile; этот этап не меняет его lifecycle.
- Command Engine/OWN/Lease/Arbitration и физический ACK/readback остаются отдельным путём. Telemetry recovery не replay-ит команды.
- Artifact ID + Generation остаются частью каждой telemetry record; этот этап не активирует Generation и не меняет FBD state migration.

## 3. Windows security acceptance — обязательная реализация

### 3.1 Trusted service identity

- Installer/Host provisioner должен определить конкретный service SID (предпочтительно virtual service account/service SID) и передать ожидаемый SID в доверенную конфигурацию Host.
- Runtime не должен определять ожидаемую identity из ACL самого WAL или из IPC Worker.
- Runtime проверяет текущую effective service token identity и подтверждает, что процесс работает под ожидаемым SID. Несовпадение — fail closed.
- Нельзя принимать только имя пользователя, display name или строку пути к executable как доказательство identity.

### 3.2 DACL проверка каталога и файла

- Проверять security descriptor через handle-based Win32 security APIs, а не только по path-based metadata.
- Проверять owner SID, DACL presence, ACE types/flags, inheritance и effective access для service SID.
- Разрешить минимально необходимые права service SID: traverse/read/write/append/attribute/synchronize для каталога/файла по реальной модели открытия; не выдавать FILE_DELETE_CHILD/WRITE_DAC/WRITE_OWNER без отдельного обоснования.
- SYSTEM и BUILTIN\Administrators могут иметь административный доступ согласно installer policy.
- Запрещать широкие principals (Everyone, BUILTIN\Users, Authenticated Users, Interactive Users и аналогичные broad groups), если они получают write/delete/WRITE_DAC/WRITE_OWNER либо возможность заменить WAL или его parent entry.
- Не считать отсутствие явного deny ACE доказательством безопасности. Проверять effective access с учётом групп и inheritance.
- Null DACL, missing DACL, unverifiable/unsupported ACE, unexpected owner, unexpected inherited write access или неоднозначная effective access проверка — fail closed.
- Проверять и parent directory, и сам файл; проверка только файла недостаточна из-за возможности подмены directory entry.
- DACL проверять для handle того же объекта, который затем используется для lock/read/write; path re-open после проверки запрещён.

### 3.3 Reparse points, path races, object identity

- Открывать parent directory и WAL с reparse-point-aware flags; отвергать reparse points на каждом поддерживаемом компоненте пути согласно принятой path policy.
- Проверять final resolved path/volume + file identity по открытым handles и подтверждать, что WAL находится внутри заранее provisioned private directory.
- Не допускать TOCTOU между security validation и последующим использованием: проверять и использовать один и тот же открытый handle.
- После получения exclusive lock повторно проверить объектную идентичность и security descriptor, чтобы исключить замену до lock acquisition.
- Неподдерживаемые network/removable filesystems или filesystem semantics должны быть явно запрещены либо вынесены в отдельную acceptance матрицу; silent fallback запрещён.

### 3.4 Installer provisioning и directory-entry durability

- Installer создаёт private Station directory и WAL с restrictive DACL до запуска Runtime.
- Создание WAL выполняется через временный файл в том же private directory, flush file contents/metadata, затем атомарная публикация final name с write-through semantics, где это поддерживается.
- Installer должен гарантировать, что финальный WAL entry не может быть заменён непривилегированным пользователем/процессом.
- Runtime не создаёт отсутствующий Windows WAL, пока отдельный tested provisioning contract не подтверждён; текущий fail-closed DEV349C behavior сохраняется.
- Повторный install/repair не должен перезаписывать существующий WAL, менять Station identity или сбрасывать commit history.
- Provisioner должен быть идемпотентным и проверять существующий объект до любых изменений.

## 4. Storage failure acceptance

Реализовать deterministic fault-injection seam за cfg(test)/test-only interface, недоступный production IPC/config:

- short write / partial record write;
- write returns access denied / sharing violation;
- disk full / quota exceeded;
- flush/sync failure;
- failure after file write but before durable flush;
- failure while truncating incomplete tail;
- failure during checkpoint-independent recovery read;
- process termination at each write/flush boundary.

Требуемая семантика:
- любой write/flush/truncate failure poisons live store handle;
- append никогда не возвращает success после failure;
- после poison запрещены дальнейшие append до close/reopen/recovery;
- recovery обрезает только доказанно incomplete final tail;
- полная record с неверным digest/identity/commit index — fail closed, bytes не изменять;
- disk-full приводит к bounded backpressure/error наверх, не к потере данных или unbounded memory queue;
- ошибки должны быть различимы для диагностики, но не раскрывать секретные пути/ACL детали неавторизованным клиентам.

Fault injection не заменяет отдельные VM/host tests с реальным заполнением тома, отказом storage и принудительным завершением процесса.

## 5. Mandatory tests / gates

### G1 — Windows identity and ACL
- expected service SID совпадает / не совпадает;
- запуск под интерактивной учётной записью вместо service SID отвергается;
- permissive DACL с Everyone/Users/Authenticated Users write отвергается;
- broad inherited write/delete ACE отвергается;
- unexpected owner, null/missing DACL, unsupported ACE отвергаются;
- разрешённая минимальная ACL принимается;
- ACL меняется между provision и runtime open — runtime отвергает;
- ACL меняется после open — handle revalidation/operational policy обнаруживает нарушение; no unsafe path reopen.

### G2 — Path/object security
- reparse point на WAL и parent directory;
- подмена final path / directory entry между проверками;
- WAL вне provisioned Station directory;
- hard link / alternate path alias согласно выбранной NTFS policy;
- directory/file identity mismatch;
- два Runtime пытаются открыть один WAL — ровно один получает exclusive lock;
- lock освобождается после аварийного завершения writer process.

### G3 — Provisioner
- чистая установка;
- повторная установка/repair с существующим WAL;
- crash до публикации final name;
- crash после публикации, до завершения install;
- отказ flush/write-through;
- restrictive ACL сохраняется после reboot;
- Runtime не создаёт отсутствующий WAL самостоятельно.

### G4 — Storage fault injection
- partial/short write;
- disk full/quota;
- access denied/sharing violation;
- flush failure;
- truncate failure;
- process kill на каждой границе;
- reopen/recovery и проверка точной commit boundary;
- no success ACK/receipt introduced.

### G5 — Cross-platform regression
- Linux существующие O_NOFOLLOW, owner/mode, private parent, lock, recovery tests не регрессируют;
- Windows exact-head CI: format, tests, clippy;
- Linux exact-head CI: format, tests, clippy;
- Worker SDK Linux/Windows + ASan/UBSan;
- Architecture Gate на exact HEAD;
- AVIC Core CI на exact HEAD;
- test report привязан к одному commit SHA, не переносится с предыдущего HEAD.

## 6. Architecture Gate — обязательный checklist каждого implementation PR

- [ ] До изменения прочитан нормативный `ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md` и все затронутые ADR.
- [ ] Указаны owner и границы всех затронутых компонентов.
- [ ] Фактический diff после реализации сверён с архитектурой.
- [ ] Command path: OWN, Authority/Lease, Arbitration, fencing; WAL не журналирует и не replay-ит физические команды.
- [ ] Deployment: Release ID / Artifact ID / Generation не смешиваются; WAL не меняет active Generation.
- [ ] Control Plane / Data Plane разделены; Supervisor не становится telemetry proxy.
- [ ] Driver policy: протокольные драйверы C Workers; KNX — единственное согласованное Python/xknx исключение.
- [ ] KNX Adapter Host lifecycle изолирован и не блокирует FBD/Station Runtime.
- [ ] Worker ↔ Station Runtime остаётся прямым bounded binary Data Plane; Worker не получает filesystem WAL access.
- [ ] FBD state migration при смене Artifact Generation не меняется и не обходится WAL recovery.
- [ ] Windows и Linux security/negative/fault-injection acceptance приложены к exact HEAD.
- [ ] ACK semantics v1.0 остаётся VOLATILE_ACCEPTED; durable ACK не добавлен.
- [ ] Legacy Python launcher/driver paths не получают новых production полномочий и не удаляются без отдельного migration gate.

## 7. Explicit non-claims / merge policy

Этот документ — acceptance contract, не реализация. Он не доказывает Windows ACL enforcement, service identity, installer provisioning, power-loss safety или production durability.

PR с реализацией DEV349D не может быть merged/production-enabled, пока G1–G5 не выполнены и Architecture Gate не пройден на exact HEAD. Не закрытые пункты должны оставаться явно перечисленными как blockers.

После DEV349D остаются отдельные этапы DEV349E (idempotency + atomic Point/Sequence publish transaction) и DEV349F (checkpoint/compaction/recovery lifecycle). Даже после них durable Worker receipt/ACK потребует отдельного versioned wire-contract review. Никакого скрытого переопределения v1.0.
