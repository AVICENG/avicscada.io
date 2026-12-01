# AVIC System Supervisor — единая нормативная архитектура V1

Дата: 29.11.2026  
Статус: **историческое нормативное решение от 29.11.2026, частично superseded**. Детальные требования к Windows/Linux process containment, lifecycle, watchdog и fencing сохраняются как техническая база Supervisor. Целевая архитектура владения Point/Signal Runtime, FBD, Command Engine, telemetry Data Plane, WAL, Deployment и HA задаётся ADR от 30.11.2026.

**Актуальный источник архитектурной истины:** `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`. Этот документ использовать только для Supervisor-specific process/lifecycle requirements, если они не конфликтуют с ADR 30.11.2026. Его прежняя схема с Python Core как владельцем Point Runtime и telemetry destination больше не является целевой.

## 1. Архитектурная цель

Rust Supervisor — отдельная системная служба AVIC, которая безопасно управляет жизненным циклом изолированных native Worker. Он должен оставаться работоспособным независимо от Python Core и не должен содержать протокольную или инженерную логику.

Базовые приоритеты AVIC: **Безопасность → Скорость → Надёжность → Удобство**.

Supervisor обеспечивает:
- единственное владение процессами Worker и их деревьями;
- аутентифицированный startup/readiness handshake;
- двунаправленный IPC с ограничениями памяти, времени и последовательности;
- generation fencing для исключения устаревших процессов и сообщений;
- watchdog процесса, IPC и прогресса Worker;
- предсказуемую остановку, аварийное завершение и восстановление;
- аудит, диагностику и метрики;
- изоляцию ресурсов и минимальные привилегии.

Supervisor **не** является PLC, не исполняет алгоритмы HVAC, не управляет точками, не выполняет BACnet/Modbus/KNX операции самостоятельно и не обходит RBAC/лицензию AVIC Core.

## 2. Целевая схема и владение

```
             Windows Service / systemd
                       |
                       v
          AVIC System Supervisor (Rust)
             |          |           |
             |          |           +-- Durable Runtime State / Audit
             |          +-------------- Local Control API
             +-- Process Containment + IPC + Watchdogs
                    |        |        |
                 C Worker  C Worker  C Worker
                            |        /
                     -------+-------/
                             |
                    Local authenticated IPC
                             |
                    Python AVIC Core
             Driver Manager / RBAC / Point Runtime
```

### 2.1 Python AVIC Core

Владеет:
- конфигурацией проекта, станции и DriverInstance;
- реестром и жизненным циклом подписанных пакетов драйверов;
- проверкой подписи пакета, совместимости, capabilities и лицензии;
- RBAC, пользовательскими полномочиями и аудитом инженерных действий;
- сопоставлением результатов Worker с точками, качеством, историей и тревогами;
- решением, какие Worker и с какими параметрами разрешено запускать.

Core не вызывает `Popen/CreateProcess` для C Worker и не завершает их напрямую. После миграции Core управляет Worker только через локальный API Supervisor.

### 2.2 Rust Supervisor

Владеет:
- всеми OS process handles и деревьями Worker;
- stdin/stdout/stderr и IPC-сессией каждого Worker;
- startup handshake, readiness, generation и fencing;
- очередями, deadlines, watchdog и restart policy;
- process containment, graceful stop, kill и reap;
- runtime state, диагностическими событиями и метриками.

Supervisor проверяет разрешение на запуск и техническую корректность launch descriptor, но не подменяет Driver Manager в управлении пакетами, подписями и лицензиями.

### 2.3 C Worker

Владеет только:
- реализацией конкретного протокола;
- сетевыми и serial соединениями;
- декодированием/кодированием протокольных сообщений;
- ограниченными внутренними очередями, тайм-аутами и диагностикой протокола.

Worker не получает прямого доступа к Point Runtime, конфигурации Core, RBAC, лицензированию или системному хранилищу секретов. stdout — только IPC. stderr — только диагностика. Протокольные debug-логи никогда не должны попадать в stdout IPC.

### 2.4 KNX

KNX остаётся согласованным Python/xknx protocol exception, но исполняется в отдельном Python Adapter Host/runner profile, lifecycle которого управляет Rust Supervisor отдельно от Native C Worker Host. Python DriverManager отвечает только за catalog/configuration/inventory, не владеет процессом. Это не разрешает Python fallback для BACnet, Modbus или других C Workers. KNX Adapter Host передаёт telemetry напрямую в Rust Station Runtime по binary bounded authenticated Data Plane; текущий in-process доступ к Python Core Point Runtime является transitional legacy path.

## 3. Граница доверия и запуск Worker

Запуск разрешён только по проверенному launch descriptor, полученному от доверенного Driver Manager через аутентифицированный Core API.

Descriptor фиксирует как минимум:
- installation_id, project_id, station_id, driver_instance_id;
- worker_id и driver_id;
- точную версию пакета и IPC contract;
- абсолютный путь внутри доверенного каталога staging/active;
- ожидаемые SHA-256 пакета и executable;
- полный набор разрешённых capabilities;
- ограниченные argv без shell;
- allowlist переменных окружения;
- лимиты CPU, памяти, процессов, handles/fds и времени;
- restart policy и параметры health checks.

Обязательные правила:
1. Никаких произвольных shell-команд и относительных путей.
2. Никаких секретов в argv, environment, stdout/stderr, crash dump или audit payload.
3. Минимальное окружение: наследование environment по умолчанию запрещено; разрешён только явный allowlist.
4. Бинарные файлы запускаются только из доверенного каталога с ограниченными ACL/правами записи.
5. Проверяются подпись пакета (Driver Manager) и digest executable (Supervisor); эти проверки не заменяют друг друга.
6. Запрещено загружать native code внутрь процесса Python Core.
7. Worker запускается с минимальными OS-привилегиями и отдельной process containment group.
8. Невозможность подтвердить путь, digest, права или launch descriptor означает отказ запуска (fail-closed).

Для защиты от TOCTOU активный пакет должен быть immutable для непривилегированных пользователей на время запуска и исполнения. Проверка хэша до запуска обязательна; после старта Supervisor сверяет фактический путь/идентичность процесса доступными средствами ОС. Если проверка не может быть выполнена достоверно, Worker не переводится в READY.

## 4. Процессная модель и изоляция ОС

Supervisor запускается менеджером служб ОС и не является дочерним процессом Python Core.

Для каждого Worker создаётся отдельная process containment boundary:
- **Windows:** Job Object с KILL_ON_JOB_CLOSE, запретом breakaway, учётом всех потомков и применимыми resource limits.
- **Linux:** отдельная session/process group; cgroup v2 или systemd scope для лимитов и контроля дерева, если доступны. Обычная process group не считается полной заменой cgroup для всех сценариев.

### 4.1 Windows: безопасное создание процесса в Job Object

Текущая схема `Command::spawn() → AssignProcessToJobObject()` не принимается как конечная: между созданием процесса и назначением Job существует окно, в котором первичный поток уже может исполняться вне требуемой containment boundary.

Нормативная целевая последовательность для Windows 10 / Windows Server 2016 и новее:

1. Создать Job Object до запуска Worker; включить `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, не разрешать breakaway и применить согласованные resource limits.
2. Создать stdin/stdout/stderr anonymous pipes. Родительские концы сделать non-inheritable; наследовать только три child-side handles через `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`.
3. Инициализировать `STARTUPINFOEXW` attribute list и добавить `PROC_THREAD_ATTRIBUTE_JOB_LIST` с заранее созданным Job handle и `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` с точным списком разрешённых child handles.
4. Вызвать `CreateProcessW` с явным абсолютным `lpApplicationName`, корректно сформированной изменяемой UTF-16 command line, `EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED` и минимальным контролируемым environment. Не передавать путь через shell.
5. Пока primary thread приостановлен, проверить `IsProcessInJob(process_handle, job_handle)`. Отсутствие подтверждения означает отказ запуска.
6. Только после успешной проверки вызвать `ResumeThread(primary_thread_handle)`. Затем закрыть thread handle и все child-side pipe handles в родительском процессе; оставить у Supervisor только нужные process/job/parent-pipe handles.
7. При любой ошибке после успешного CreateProcess сохранить исходную ошибку, вызвать `TerminateProcess`, дождаться завершения через process handle, закрыть thread/process/pipe handles и Job handle; ошибка cleanup должна быть отражена отдельно, а не скрыта.

Для этого потребуется Windows-specific launcher и единая внутренняя абстракция процесса/stdio вместо прямой зависимости всего Supervisor от `std::process::Child`. Нельзя извлекать primary thread handle обходным поиском потоков по PID. На неподдерживаемой версии Windows или при невозможности применить creation-time Job assignment запуск должен завершаться fail-closed; небезопасный fallback запрещён.

`PROC_THREAD_ATTRIBUTE_JOB_LIST` документирован как список Job handles для назначения создаваемому процессу и поддерживается начиная с Windows 10 / Windows Server 2016. Инженерное разъяснение Microsoft описывает назначение Job до допуска initial thread к исполнению. При этом публичная документация не даёт полной транзакционной гарантии на все сценарии аварийного завершения создателя посреди `CreateProcessW`; архитектура не должна заявлять такую гарантию без отдельного подтверждения Microsoft.

Acceptance DEV319: реальный Worker fixture не исполняет entrypoint до проверки membership; после Resume запускается; после закрытия последнего Job handle завершаются Worker и потомки; все ошибочные пути закрывают handles и не оставляют работающих процессов; CI Windows компилирует и выполняет тесты.

Supervisor обязан:
- владеть process handle и всеми IPC handles;
- не допускать непредусмотренного наследования handles;
- закрывать родительские копии child-only handles после spawn;
- гарантировать bounded stop и reap;
- не запускать новый экземпляр той же DriverInstance, пока завершение старого дерева не подтверждено.

Если подтверждение очистки дерева невозможно, состояние остаётся fenced/error; повторный запуск запрещён до разрешения ситуации. PID сам по себе не доказывает идентичность процесса и не заменяет process handle/containment identity.

### 4.2 Linux: cgroup v2 process-tree containment

Текущая process group остаётся только базовым механизмом и не считается полной границей: потомок может создать новую session/process group. Для strict Worker profile обязательна отдельная cgroup v2 на каждое поколение Worker.

Нормативная схема:

1. Supervisor обнаруживает unified cgroup v2 mount, доступный delegated subtree и необходимые controllers. Не создавать cgroups под неделегированным системным корнем и не менять глобальные настройки хоста.
2. Создать отдельный leaf cgroup с непрозрачным внутренним идентификатором installation/worker/generation; пользовательские ID нельзя напрямую вставлять в filesystem path.
3. Настроить ресурсные лимиты до запуска: `memory.max`, `cpu.max`, `pids.max` по профилю Worker. Отсутствие обязательного controller или permission — отказ strict launch.
4. Запускать процесс непосредственно внутри target cgroup через `clone3(CLONE_INTO_CGROUP)` с fd этой cgroup. Не использовать обычный spawn с последующим переносом PID: он оставляет период исполнения вне лимитов и containment.
5. `CLONE_INTO_CGROUP` документирован с Linux 5.7. Для строгой остановки всего дерева требуется `cgroup.kill`, доступный в non-root cgroup с Linux 5.14+: запись `1` завершает процессы в cgroup и descendants, включая concurrent forks и защищая операцию от migration races.
6. При stop/crash писать `1` в `cgroup.kill`, ждать `cgroup.events: populated=0`, затем reap leader и удалить leaf cgroup. STOPPED не публиковать, пока cgroup не опустела и leader не собран.
7. Supervisor остаётся единственным владельцем права записи в `cgroup.kill`; этот интерфейс не делегируется Worker или драйверному пакету. Worker не получает write access к родительскому delegated subtree.

Strict profile fail-closed, если отсутствуют unified cgroup v2, delegated permissions, clone3/CLONE_INTO_CGROUP или cgroup.kill. Process group SIGKILL не является скрытым fallback. Для нестрогого диагностического профиля process group может использоваться только при явной политике и без заявления production containment.

Acceptance:
- fixture запускается уже в отдельном cgroup до первого user instruction;
- потомок вызывает setsid() и создаёт дополнительный fork; cgroup.kill завершает всё дерево;
- конкурентный fork во время kill не оставляет живых потомков;
- resource controller limits применяются до запуска и подтверждаются через cgroup files;
- после stop populated=0, leader reaped, cgroup удалена;
- отказ в delegation/permissions/ядре даёт понятную fail-closed ошибку.

## 5. Контракты IPC

Есть два разных контракта. Их нельзя смешивать.

### 5.1 Core ↔ Supervisor Control API

Локальный управляющий API:
- Windows: Named Pipe с ACL на конкретную service identity и разрешённую группу AVIC;
- Linux: Unix Domain Socket с владельцем, группой и строгими файловыми правами;
- TCP loopback не является default и может появиться только отдельным архитектурным решением с взаимной аутентификацией.

Минимальный envelope:
- contract и version;
- message_id, correlation_id, idempotency_key;
- operation;
- client identity / authorization context;
- worker_id и полный DriverInstance scope;
- expected_generation;
- deadline;
- payload.

Ответ содержит correlation_id, result/status, stable error_code, retryable, active generation и payload.

Операции первой версии: Register/Start, Stop, Restart, Status, Diagnostics, SubscribeEvents. Stop/Restart должны быть безопасны при повторной доставке через idempotency key. Core не получает произвольную команду shell или произвольный executable path.

Каждый вызов проходит аутентификацию локального клиента и авторизацию операции. Факт локального подключения не является авторизацией. Supervisor проверяет, что запрошенный DriverInstance и launch descriptor разрешены Core/Driver Manager; полномочия пользователя проверяются Core до вызова.

### 5.2 Supervisor ↔ C Worker

Существующий framed JSON transport может быть сохранён как IPC v1:
- 4-byte big-endian length;
- UTF-8 JSON body;
- жёсткий предел размера кадра;
- строгая схема и версия контракта.

Каждое сообщение обязано иметь:
- contract/version;
- message type;
- worker_id;
- supervisor_epoch;
- generation_id;
- sequence;
- correlation_id (для request/response);
- deadline/TTL там, где это применимо;
- payload.

Supervisor проверяет framing, schema, scope, epoch, generation, sequence и correlation до передачи данных в Core. Python Core повторно проверяет права, scope и binding перед изменением Point Runtime.

Для каждого Worker:
- один reader владеет stdout;
- один writer владеет stdin;
- отдельный непрерывный stderr drainer;
- bounded очереди по числу сообщений и суммарным байтам;
- request/response correlation registry;
- monotonic deadlines и cancellation;
- control/lifecycle traffic имеет приоритет над обычной диагностикой и протокольными запросами.

stdout содержит исключительно IPC framing. Любой посторонний stdout — нарушение контракта. Повреждённый frame, invalid UTF-8/JSON, неверная версия, sequence regression, scope mismatch или generation mismatch приводит к отклонению сообщения и fencing/quarantine по классификации нарушения. Молчаливое продолжение запрещено.

Очереди не могут быть unbounded. Потеря обычной telemetry допускается только по явно определённой drop/coalesce policy со счётчиком потерь. Lifecycle, response, fault и critical event нельзя молча терять: при невозможности гарантировать доставку сессия переводится в DEGRADED/UNRESPONSIVE и блокируется безопасным образом.

## 6. Startup и READY handshake

`spawn()` и наличие PID означают только, что ОС создала процесс. Это **не READY**.

Последовательность:
1. Driver Manager подготавливает и активирует проверенный пакет.
2. Core отправляет Supervisor разрешённый launch descriptor.
3. Supervisor проверяет descriptor, путь, digest, ограничения и права.
4. Supervisor резервирует новое fencing generation и supervisor_epoch.
5. Supervisor создаёт containment boundary и IPC pipes, затем запускает Worker.
6. Supervisor активирует stdout reader и stderr drainer, writer готов к работе.
7. Supervisor отправляет по выделенному IPC каналу одноразовый случайный challenge вместе с ожидаемыми worker_id, scope, epoch, generation и contract version.
8. Worker отвечает READY handshake, содержащим challenge, свою protocol/contract version, worker_id, scope, epoch, generation и полный набор capabilities.
9. Supervisor проверяет challenge, все immutable identity поля, capabilities, sequence и состояние IPC reader/writer.
10. Supervisor переводит Worker в READY и публикует событие Core.

Challenge передаётся только по выделенному каналу, унаследованному конкретным child process; его нельзя публиковать в логах или общем endpoint. Challenge подтверждает владение выделенной IPC-сессией, но не заменяет проверку подписи пакета и executable digest. Worker не может сам объявить себя READY.

Любое несовпадение, timeout, premature EOF или невозможность проверить обязательный атрибут означает отказ READY и переход в QUARANTINED либо FAILED согласно причине. До READY команды протокольного обслуживания и публикация значений запрещены.

## 7. Generation fencing и перезапуск Supervisor

Fencing token — пара:
- `supervisor_epoch`: уникальный идентификатор запуска системной службы;
- `generation_id`: монотонный номер экземпляра конкретного Worker внутри установки.

Generation должен быть уникален не только при рестарте Worker, но и после аварийного перезапуска Supervisor. Счётчик только в RAM недостаточен.

Нормативные правила:
1. Перед каждым spawn Supervisor атомарно резервирует следующее generation в своём защищённом durable state.
2. Резервирование выполняется до запуска процесса; пропуски номеров допустимы, повторное использование запрещено.
3. При повреждении/потере durable state Supervisor не начинает счёт с нуля. Он входит в безопасный режим и требует восстановления/новой установки epoch с явным fencing всех прежних процессов.
4. При старте Supervisor создаёт новый supervisor_epoch, проверяет и завершает все оставшиеся процессы/containment groups, принадлежащие предыдущей сессии, до приёма новых Worker.
5. Старое поколение немедленно revoked при остановке, crash, watchdog timeout, IPC violation или restart.
6. Любые поздние сообщения, ответы, heartbeat и события с чужими epoch/generation отвергаются и журналируются.
7. Core принимает данные только от активного поколения, которое он ожидает для конкретного DriverInstance.
8. Новый Worker не запускается, пока старое дерево процессов не подтверждено завершённым.

Это исключает PID reuse, delayed response и race между stop/restart. Generation fencing является обязательным условием публикации данных в Point Runtime.

## 8. Lifecycle state machine

Состояния Worker:
- REGISTERED — конфигурация и launch descriptor проверены, процесс не запущен.
- STARTING — процесс создан; выполняется handshake и инициализация.
- READY — identity, capabilities, IPC и readiness handshake подтверждены.
- DEGRADED — процесс жив, но health показатели частично нарушены; политика определяет допустимые операции.
- UNRESPONSIVE — потерян heartbeat/progress или нарушен request deadline; новые обычные запросы блокируются.
- QUIESCING — прекращён приём новых запросов, выполняется bounded drain.
- STOPPING — выполняется shutdown/termination.
- STOPPED — штатная остановка подтверждена, дерево завершено.
- EXITED — процесс неожиданно завершился; exit reason сохранён.
- BACKOFF — ожидание разрешённого retry.
- RECOVERING — новый экземпляр стартовал и проходит полную проверку до READY.
- FAILED_LOCKOUT — бюджет рестартов исчерпан; автоматический запуск запрещён.
- DISABLED — отключён администратором/политикой.
- QUARANTINED — нарушение доверия, identity, framing или security; автоматический restart запрещён.

Process liveness, Worker health, IPC health, host resource health и Core connectivity — отдельные измерения, а не подменяют собой lifecycle state.

Ключевые переходы:
- REGISTERED → STARTING → READY;
- STARTING → QUARANTINED / EXITED / STOPPING;
- READY → DEGRADED / UNRESPONSIVE / QUIESCING / QUARANTINED / EXITED;
- DEGRADED → READY только после успешной повторной health validation; иначе UNRESPONSIVE/STOPPING;
- UNRESPONSIVE → RECOVERING или QUARANTINED;
- RECOVERING → READY только после полного нового handshake; также BACKOFF/FAILED_LOCKOUT/QUARANTINED;
- QUIESCING → STOPPING → STOPPED;
- EXITED → BACKOFF → STARTING;
- BACKOFF → STARTING / DISABLED / FAILED_LOCKOUT;
- QUARANTINED → DISABLED только административным действием после расследования;
- FAILED_LOCKOUT → RECOVERING только явным операторским разрешением с audit reason.

Никакой переход не меняет состояние напрямую без проверки разрешённого ребра и записи события. Нельзя переводить процесс в READY из-за одного PID, heartbeat или успешного spawn.

## 9. Watchdogs и health model

Независимо отслеживаются:
1. Supervisor liveness — внешний Service Manager ОС.
2. Worker process liveness — OS process handle и containment.
3. Worker progress — heartbeat с epoch/generation и возрастающим sequence.
4. Request watchdog — deadline каждого запроса и его correlation.
5. IPC watchdog — framing, очередь, EOF, backpressure и reader/writer health.
6. Host resource monitor — CPU, RSS/working set, память, диск, handles/fds, threads, queue occupancy.
7. Core connectivity — доступность и сессия Core, без автоматического убийства Worker только из-за временной потери Core.

Все интервалы измеряются monotonic clock. Таймауты задаются профилями по типу Worker и операциям, а не одним глобальным числом. Heartbeat не доказывает завершение зависшего сетевого запроса: progress и request watchdog независимы.

Перед принудительным завершением Supervisor:
- фиксирует reason code и временную шкалу;
- сохраняет ограниченный stderr tail и диагностические события;
- при поддержке запрашивает bounded dump;
- отзывает fencing token и блокирует новые запросы;
- выполняет ступенчатое завершение с конечными deadlines.

## 10. Stop, crash и recovery

Graceful stop:
1. QUIESCE — закрыть приём новых запросов.
2. DRAIN — дать завершиться принятым операциям в пределах drain deadline.
3. CANCEL — отменить оставшиеся запросы.
4. SHUTDOWN — отправить Worker shutdown.
5. дождаться grace period;
6. отправить OS graceful termination;
7. по истечении kill deadline завершить containment group целиком;
8. дождаться reap, закрытия pipes и writer/reader/drainer задач;
9. записать STOPPED только после подтверждённого завершения дерева.

При аварии Core Worker не должен автоматически останавливаться только из-за потери Core. При аварии Supervisor внешний Service Manager перезапускает службу; новый epoch fencing и очистка старых containment groups происходят до старта новых Worker.

Restart policy:
- exponential backoff + jitter;
- sliding-window restart budget;
- circuit breaker / FAILED_LOCKOUT;
- отдельная классификация crash, watchdog timeout, protocol transient error, invalid IPC/security error и host resource exhaustion;
- reset restart counter только после устойчивого READY в заданном интервале;
- ручной restart требует audit reason;
- автоматический reboot хоста запрещён по умолчанию;
- отказ одного Worker не перезапускает остальные.

Transient protocol errors не являются причиной перезапуска процесса. Ошибка BACnet/Modbus ответа обрабатывается протокольным Worker; Supervisor реагирует на процессные, IPC и системные нарушения.

## 11. Security, secrets и audit

- минимальная service identity для Supervisor и отдельная минимально привилегированная identity/ограничения Worker;
- ACL/permissions для control endpoint и IPC handles;
- никаких скрытых developer backdoors;
- никаких секретов в argv/environment/logs/dumps;
- SecretStore delivery — отдельный защищённый механизм, с минимальным scope и сроком жизни;
- подписанный пакет и лицензия AVIC — разные проверки;
- read-only Discovery; field writes запрещены до отдельного security design;
- отключение/удаление Worker не удаляет пользовательские точки, историю, мнемосхемы и связи;
- audit append-only с ротацией и ограниченным размером, защита от несанкционированного изменения.

Каждое событие содержит как минимум event_id, UTC timestamp, monotonic offset, host/installation, worker_id, driver_instance scope, supervisor_epoch, generation, severity, category, state_before/state_after, reason_code, correlation_id, PID/exit code, restart attempt и diagnostic reference.

## 12. Производительность

Supervisor не должен создавать лишнюю сериализацию на каждую точку или помещать протокольную обработку в Rust. IPC работает пакетно там, где это не нарушает latency/semantics.

Измерять отдельно:
- C Worker без Supervisor (baseline);
- C Worker через Rust IPC;
- полный путь до Point Runtime;
- p50/p95/p99 latency, throughput, CPU, RSS, queue wait, queue occupancy, drops/retries;
- холодный/тёплый старт и восстановление после отказа;
- Windows и Linux.

Нельзя заявлять «нулевые накладные расходы» без воспроизводимых измерений и acceptance budgets.

## 13. Этапы реализации — строго в этой последовательности

**S0 — Architecture freeze**
- утвердить этот контракт;
- сверить существующие DEV docs и код;
- зафиксировать schema и state transition table;
- не добавлять новый функциональный код до устранения архитектурных противоречий.

**S1 — Process host hardening**
- verified launch descriptor;
- process containment Windows/Linux;
- deterministic stop/reap;
- безопасное владение pipes и отсутствие orphan descendants.

**S2 — IPC session**
- строгий envelope parser;
- challenge/response handshake;
- worker identity verification;
- correlation/deadlines/backpressure;
- stdout/stderr isolation.

**S3 — Lifecycle and fencing**
- durable supervisor_epoch/generation;
- enforced transition machine;
- heartbeat/progress/request watchdog;
- restart budget, jitter, lockout, quarantine.

**S4 — Local Core API**
- Named Pipe/UDS;
- client authentication/authorization;
- idempotency, versioning, event stream;
- Python adapter and contract tests.

**S5 — Migration**
- consumer audit всех Python subprocess/launcher paths;
- миграция одного C Worker end-to-end;
- затем остальных C Workers;
- удаление legacy launcher только после доказанного parity;
- fail-closed при отсутствии Supervisor/Worker.

**S6 — Acceptance**
- полный Linux + Windows matrix;
- fault injection, simulator и физические устройства;
- нагрузочные/latency/resource tests;
- crash/restart Supervisor и Core;
- отсутствие orphan processes и stale Point Runtime updates;
- аудит и security review.

## 14. Обязательные критерии приёмки

- Windows Job Object и Linux process group/cgroup реально завершают потомков.
- Worker не получает READY без полного challenge/identity/capability handshake.
- Нельзя принять сообщение со старым epoch/generation или sequence.
- Generation не повторяется после restart Worker и restart Supervisor.
- Worker с живым PID, но без прогресса, обнаруживается.
- Заполненные очереди не блокируют control plane и не растут без ограничений.
- stdout flood, stderr flood, partial frame, oversized frame, invalid JSON, EOF и broken pipe обрабатываются детерминированно.
- stop/restart имеют конечные deadlines и не оставляют orphan processes/threads.
- Crash loop приводит к FAILED_LOCKOUT; security violation — к QUARANTINED.
- Потеря Core не вызывает опасного автоматического останова локально автономных Worker.
- Старые/повторные ответы не обновляют Point Runtime.
- Linux и Windows проходят fmt/test/Clippy, Python/C regression и fault-injection matrix.
- Hardware acceptance проводится отдельно от simulator acceptance.

## 15. Фактический статус кода на момент фиксации документа

**Уже присутствует в ветке PR #32 (не означает принятие CI):**
- Rust crate и базовый child process start/stop/reap;
- framed IPC helpers;
- stdout reader, stderr drainer и bounded stdin writer с count/byte budget;
- ограниченная restart policy MVP;
- lifecycle enum/transition helper и identity/generation primitives;
- подключение части lifecycle состояний к ManagedWorker;
- generation увеличивается при restart в рамках текущего объекта Supervisor.

**Ещё не реализовано или не доказано:**
- durable generation и supervisor_epoch после рестарта службы;
- полный enforced state machine как единственный путь изменения состояния;
- фактический authenticated READY handshake с C Worker;
- runtime envelope generation/epoch fencing на всех входящих и исходящих сообщениях;
- verified launch descriptor с защитой от TOCTOU;
- Windows Job Objects и Linux process group/cgroup;
- heartbeat/progress/request watchdog;
- полная restart policy с jitter/sliding window/circuit breaker;
- локальный Core Control API с ACL и авторизацией;
- интеграция Python Driver Manager и миграция всех process launch paths;
- performance baseline и hardware acceptance.

До закрытия этих пунктов Supervisor остаётся инфраструктурным MVP и не может считаться production-ready. Каждый этап должен сопровождаться русским build/test journal, тестами и явным перечнем ограничений. Нельзя отмечать функцию реализованной только по наличию типа, enum, документа или unit test на изолированный helper.
