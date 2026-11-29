# AVIC System Runtime — проектная спецификация Supervisor (DEV306)

Статус: **архитектурное решение / проектная спецификация**. Это не заявление о реализованной функциональности. Код Rust Supervisor должен приводиться к этой спецификации поэтапно; каждый этап проходит Linux и Windows CI.

## 1. Назначение и границы ответственности

AVIC System Supervisor — независимый от AVIC Core системный процесс на Rust. Он отвечает за жизненный цикл дочерних C Worker процессов и собственную диагностику. Он не реализует протоколы, не интерпретирует значения точек и не принимает инженерных решений.

Разделение:
- **Rust Supervisor:** spawn/stop/restart, process-tree containment, IPC transport, watchdog, health state, restart budget, generation fencing, resource telemetry, audit events.
- **C Worker:** конкретный протокол (BACnet, Modbus TCP/RTU, MQTT, SNMP и др.), сетевые/serial операции, ограниченные очереди и deadlines на уровне протокола.
- **Python AVIC Core:** конфигурация и реестр драйверов, инженерные сценарии, API/UI, Point Runtime, качество данных, история, тревоги, identity resolution, RBAC и бизнес-логика.
- **KNX:** отдельное архитектурное исключение — протокольный движок Python.
- Отсутствующий или не прошедший readiness C Worker означает fail-closed. Никакого скрытого Python/Rust fallback для протокола.

Supervisor не является safety PLC и не заменяет аппаратные interlocks, PLC watchdog или локальную автономную логику контроллера.

## 2. Уроки Tridium и Siemens — что перенимаем

### Tridium Niagara Platform Guide

Niagara отделяет Platform Daemon от процесса Station. Daemon живёт независимо, управляет станциями, предоставляет Application Director, поддерживает Auto-Start и Restart on Failure. Engine Watchdog получает периодические признаки прогресса от Station; при остановке счётчика/отсутствии отчёта платформа может снять диагностический dump и применить отдельную политику (Log Only / Terminate / Reboot). Перезапуски ограничиваются Failure Reboot Limit/Period; после исчерпания лимита станция остаётся в failed state.

Для AVIC принимаем:
- независимый управляющий процесс;
- отдельный watchdog прогресса, не равный проверке PID;
- управляемые Auto-Start и Restart on Failure;
- диагностику до принудительного завершения;
- ограничение restart storm и состояние FAILED_LOCKOUT;
- graceful stop отдельно от аварийного kill.

Не копируем безусловный reboot host: автоматическая перезагрузка ОС по отказу одного Worker запрещена по умолчанию.

### Siemens SIMATIC S7-1500 / System Diagnostics

Siemens строит системную диагностику на уровне CPU/firmware, независимо от циклической пользовательской программы. События устройств/модулей поступают в единый диагностический механизм и одинаково отображаются в инженерном инструменте, web server, HMI и CPU display. Системная диагностика остаётся доступной даже при CPU STOP. Отдельно различаются аппаратные/ресурсные проблемы и ошибки пользовательского приложения.

Для AVIC принимаем:
- диагностический контур Supervisor не зависит от Python Core или C Worker;
- единый нормализованный формат событий для CLI, Core API, журналов и UI;
- диагностика ресурсов хоста отделена от здоровья приложения/Worker;
- состояние неисправности не скрывается фактом успешного перезапуска;
- причины и первичные события сохраняются, а не перезаписываются последним статусом.

## 3. Архитектура процессов

На узле работает системная служба avic-system-runtime (Rust). Она запускается менеджером служб ОС и не должна быть дочерним процессом Python Core.

    Windows Service / systemd
              |
              v
     AVIC System Supervisor (Rust)
       |       |        |       |
       |       |        |       +-- Diagnostics & Event Journal
       |       |        +---------- Resource / Health Monitor
       |       +------------------- Local Control Endpoint
       |
       +-- Process Containment
       |      +-- C BACnet Worker
       |      +-- C Modbus Worker
       |      +-- C MQTT Worker
       |      +-- C SNMP Worker
       |
       +-- Worker Watchdogs / Restart Policy / Fencing
              ^
              |
        Python AVIC Core
        (config, API, UI, points, history)

Правила:
1. Supervisor стартует раньше Core и может работать без него.
2. Core подключается к локальному control endpoint; потеря Core не останавливает работающие C Workers автоматически.
3. Только Supervisor создаёт, останавливает и перезапускает C Worker процессы.
4. Core не имеет прямого права spawn/kill C Worker. Старый Python launcher удаляется только после полного consumer audit и миграции всех путей.
5. Каждый Worker имеет отдельный процесс и отдельный IPC канал; никакого общего stdout между Worker.
6. На Windows использовать Job Objects с KILL_ON_JOB_CLOSE и ограничениями ресурсов; на Linux — отдельную process group/session и, где доступно, cgroup v2/systemd scope. Нельзя считать один PID достаточной изоляцией.
7. Supervisor должен быть единственным владельцем дескрипторов процессов и каналов.

## 4. Жизненный цикл Worker

Нормативные состояния:
- REGISTERED — конфигурация проверена, процесс не запущен.
- STARTING — процесс создаётся и проходит protocol handshake.
- READY — handshake завершён, Worker подтвердил готовность обслуживать запросы.
- DEGRADED — процесс жив, но health checks показывают частичную деградацию.
- UNRESPONSIVE — heartbeat/progress или запросы просрочены; новые команды блокируются по политике.
- STOPPING — выполняется graceful shutdown.
- STOPPED — штатно завершён.
- EXITED — процесс завершился неожиданно.
- BACKOFF — ожидание перед разрешённой попыткой рестарта.
- RECOVERING — новый процесс запущен, выполняются проверки до READY.
- FAILED_LOCKOUT — лимит восстановления исчерпан; автоматический запуск запрещён до ручного подтверждения/изменения политики.
- DISABLED — администратор отключил Worker.
- QUARANTINED — нарушен протокол/безопасность/целостность; автоматический restart запрещён до расследования.

Переход в READY разрешён только после:
1. процесса с ожидаемым executable identity/hash и корректными аргументами;
2. protocol version handshake;
3. проверки capabilities и обязательных функций;
4. подтверждения Worker, что внутренние ресурсы и протокольный стек инициализированы;
5. проверки поколения запуска (generation_id);
6. подтверждения Supervisor, что IPC reader/writer активны.

Успешный spawn() или наличие PID не означает READY.

## 5. Три независимых уровня наблюдения

### 5.1 Process liveness
- процесс существует;
- ОС не сообщила exit;
- process handle и containment group доступны.

Это только ответ на вопрос «процесс ещё существует?», не «он работает?».

### 5.2 Worker progress / application health
- Worker посылает heartbeat с generation_id, монотонным sequence, временем uptime и состоянием внутренних очередей;
- heartbeat генерируется из основного event loop или независимого supervisor-thread Worker, но не из потока, который может заблокироваться на сетевом запросе;
- отдельные операции имеют request deadline и correlation ID;
- Supervisor отслеживает не только heartbeat, но и прогресс завершения запросов, заполнение очередей, зависшие операции, рост ошибок и reconnect loops;
- heartbeat не должен считаться доказательством исправности протокола, если protocol operation зависла.

### 5.3 Host resource health
Отдельно измеряются CPU, RSS/working set, свободная память, дисковое пространство, file descriptors/handles, thread count, queue occupancy и частота рестартов. Порог и длительность превышения задаются политикой; кратковременный пик не должен автоматически вызывать kill. Нехватка ресурсов хоста и отказ одного Worker — разные причины и разные действия.

Итоговый статус узла формируется из отдельных статусов, не схлопывая их в один boolean:
process_health, worker_health, host_resource_health, supervisor_health, core_connectivity.

## 6. Watchdog и обнаружение зависания

Нужны независимые watchdogs:
1. **Supervisor self-watchdog:** внешний Service Manager ОС контролирует процесс Supervisor. Внутренний поток не может сам достоверно подтвердить собственное зависание.
2. **Worker process watchdog:** отслеживает exit и process handle.
3. **Worker progress watchdog:** проверяет свежесть heartbeat и advancement sequence.
4. **Request deadline watchdog:** отслеживает конкретные запросы/операции.
5. **IPC watchdog:** обнаруживает разрыв канала, некорректные кадры, переполнение/застой очереди.
6. **Host resource monitor:** выявляет ресурсное истощение.

Таймауты задаются отдельно по типу Worker и операции. Нельзя вводить один глобальный heartbeat timeout для SNMP, BACnet, Modbus и MQTT: у них разная природа нагрузки. Для периодов использовать monotonic clock, не системные часы.

Прежде чем убивать зависший процесс:
- зафиксировать первопричину и временную шкалу;
- сохранить bounded stderr tail и последние диагностические события;
- попытаться запросить stack/thread dump, если поддерживается безопасно и ограничено по времени;
- пометить старое поколение fencing token как недействительное;
- прекратить приём новых запросов для старого поколения;
- выполнить termination по ступеням.

## 7. IPC: transport и protocol

Текущий length-prefixed JSON v1 (4-byte big-endian length, max 1 MiB) можно сохранить как внутренний transport для Worker, но он не должен оставаться единственным IPC контрактом между Core и Supervisor.

### Core ↔ Supervisor control API

Нужен отдельный локальный endpoint:
- Windows: Named Pipe с ACL на конкретную service identity и разрешённую группу AVIC;
- Linux: Unix Domain Socket с владельцем/группой и файловыми правами;
- TCP loopback не использовать как default; если когда-либо потребуется — только с взаимной аутентификацией и явной настройкой.
- обязательные поля: contract, version, message_id, correlation_id, timestamp, operation, worker_id, generation_id, deadline_ms, payload;
- ответ содержит correlation_id, status, error_code, retryable, generation_id, payload;
- строгие схемы, лимиты размеров, лимиты частоты, отказ от неизвестных критических версий и полей;
- команды start/stop/restart идемпотентны или имеют idempotency key;
- endpoint проверяет локальную идентичность клиента и RBAC-политику; нельзя доверять одному факту, что клиент подключился локально.

### Supervisor ↔ C Worker

- stdin/stdout framing допустим как первый transport; stderr только диагностика.
- Нельзя блокировать управляющий поток записью в stdin.
- Для каждого Worker отдельная bounded outgoing queue с явным try_send/deadline и политикой backpressure.
- Один writer task владеет stdin; reader task владеет stdout; stderr drainer работает постоянно.
- Очередь ограничена и по числу сообщений, и по суммарным байтам.
- При заполнении очереди команда отклоняется явной ошибкой QUEUE_FULL/DEADLINE_EXCEEDED; бесконечного ожидания и неограниченного роста памяти нет.
- Каждый request получает correlation ID; поздний ответ старого поколения игнорируется и регистрируется.
- IPC framing error, invalid UTF-8/JSON, неверная версия, превышение frame limit или нарушение последовательности переводят Worker в QUARANTINED либо UNRESPONSIVE по типу нарушения; молча продолжать работу запрещено.

## 8. Deadlines, cancellation и backpressure

Deadline задаётся на входе Core и передаётся через Supervisor к Worker. На каждом hop оставшееся время уменьшается; новый слой не может продлить истёкший deadline.

- операции имеют deadline_ms и cancellation token;
- cancellation кооперативная, но ограниченная по времени;
- если Worker не прекращает операцию — Supervisor применяет принудительное завершение по escalation policy;
- очередь ограничена count + bytes;
- команды при перегрузке отклоняются, а не копятся;
- приоритеты: lifecycle/health/control-plane выше диагностических запросов; обычные протокольные чтения не должны вытеснять stop/heartbeat;
- не использовать unbounded channels;
- timeout отправки, timeout получения и полный operation deadline — разные метрики.

## 9. Остановка и завершение процесса

Штатная остановка:
1. QUIESCE: прекратить приём новых операций;
2. DRAIN: ограниченно завершить уже принятые запросы;
3. CANCEL: отменить оставшиеся запросы;
4. SHUTDOWN: отправить Worker shutdown command;
5. ждать grace_period;
6. отправить OS graceful termination (где применимо);
7. по истечении kill deadline завершить весь process tree через Job Object/process group;
8. дождаться reaping процесса и закрытия pipe tasks.

Все этапы ограничены deadlines. Supervisor не должен зависнуть на stop. Для аварийного падения Core и для пользовательского stop применяются разные политики.

## 10. Restart policy без restart storm

Restart — не реакция на любую ошибку. Сначала классифицируется причина:
- ожидаемый exit после stop — не restart;
- crash/abnormal exit — restart policy;
- heartbeat timeout — dump, fence, terminate, restart в пределах бюджета;
- transient network/protocol error — Worker остаётся жив, применяется протокольная reconnect policy;
- invalid IPC/schema/security violation — quarantine, не слепой restart;
- host resource exhaustion — ограниченная деградация и защита узла; restart не должен усугублять перегрузку.

Политика:
- exponential backoff с jitter;
- sliding window restart budget (например, настраиваемые N рестартов за T минут);
- circuit breaker и FAILED_LOCKOUT;
- reset счётчика только после длительного стабильного READY, а не сразу после spawn;
- отдельные лимиты для crash, watchdog timeout и ручного restart;
- ручной restart требует причины и audit event;
- host reboot запрещён как автоматическое действие по умолчанию;
- рестарт одного Worker не должен каскадно перезапускать остальные.

## 11. Generation fencing и защита от старых процессов

Каждый успешный запуск получает монотонный generation_id (персистентный/неповторяемый в пределах узла). Любое сообщение, ответ или heartbeat содержит generation.

При restart:
1. старое generation немедленно помечается revoked;
2. старые запросы отменяются и не могут изменить состояние Core;
3. старые ответы отбрасываются;
4. новый Worker получает новый generation;
5. READY возможен только после подтверждения нового generation.

PID не является идентификатором поколения: ОС может повторно использовать PID. Fencing защищает от поздних ответов старого процесса и гонок рестарта.

## 12. Безопасность

- запускать Worker под минимально привилегированной service identity;
- не наследовать ненужные environment variables, handles, токены и секреты Core;
- секреты протоколов передавать через ограниченный механизм secret delivery, не через command line и не через логи;
- проверять путь, подпись/хэш и разрешённый каталог executable; не запускать произвольные пути из пользовательской конфигурации;
- ACL для Named Pipe / UDS; защита от подмены endpoint и symlink/path traversal;
- ограничивать CPU, memory, handles/fds и количество процессов;
- аудит start/stop/restart/config change/lockout/override;
- не иметь скрытых developer backdoors;
- Supervisor не выполняет field writes и не обходит RBAC Core.

## 13. Диагностическая модель

Единое событие:
event_id, timestamp_utc, monotonic_offset, host_id, worker_id, generation_id, severity, category, state_before, state_after, reason_code, correlation_id, pid, exit_code, restart_attempt, diagnostic_ref.

Источники событий:
- OS process exit и signal;
- worker heartbeat/progress;
- IPC errors and queue saturation;
- resource thresholds;
- protocol worker self-diagnostics;
- Core connectivity;
- Supervisor self-health.

События хранятся append-only с ограничением размера/ротацией и защищённым доступом. Последний статус не заменяет историю. Один и тот же диагностический факт публикуется в CLI, Core API и UI через общий контракт.

## 14. Надёжность при отключении центральной SCADA

Локальный AVIC Edge должен продолжать работу независимо от центрального AVIC Supervisor/Core, если его локальная конфигурация и лицензия действительны. Потеря центрального узла не является причиной остановки C Workers или локального управления. Восстановление связи не должно повторно проигрывать старые команды управления. Любые команды имеют TTL, generation и проверку актуальности.

## 15. План реализации и критерии приёмки

### Phase A — текущий Rust crate hardening
- writer task + bounded outgoing queue;
- count/byte bounds, send deadline, cancellation;
- frame validation и structured error codes;
- deterministic stop and process reaping;
- unit tests на блокирующий stdin, заполнение очереди, dropped receiver, broken pipe, oversized frame, malformed frame.

### Phase B — lifecycle state machine
- перечисленные состояния и разрешённые переходы;
- readiness handshake;
- heartbeat sequence + generation;
- monotonic timers;
- restart budget, jitter, circuit breaker;
- state transition/property-based tests.

### Phase C — OS containment
- Windows Job Objects;
- Linux process group/cgroup integration;
- descendant process kill tests;
- crash of Supervisor / service restart tests;
- resource limits and process identity checks.

### Phase D — Core control endpoint
- Named Pipe / UDS;
- versioned request/response envelope;
- authentication/ACL and authorization;
- deadlines/correlation/idempotency;
- integration tests from Python Core on Windows and Linux.

### Phase E — migration and removal of legacy launcher
- consumer audit for every Python spawn/kill path;
- route all lifecycle operations through Rust;
- remove old launcher only when no production call sites remain;
- fail-closed tests when Supervisor or C Worker is absent.

### Mandatory acceptance matrix
- Linux + Windows;
- repeated start/stop/restart;
- crash and forced kill;
- Worker hang with live PID;
- heartbeat stale while process alive;
- slow/non-reading stdin and full outgoing queue;
- stdout flood / stderr flood;
- partial frame, oversized frame, invalid UTF-8/JSON;
- late response from previous generation;
- restart storm and lockout;
- Supervisor crash/restart;
- Core disconnect/reconnect;
- child process tree cleanup;
- CPU/memory/disk pressure;
- secret non-disclosure;
- audit trail continuity.

No PR is merge-ready until all required jobs pass and acceptance evidence is attached. A passing unit test suite alone is not proof of industrial reliability.

## 16. Источники для архитектурного сравнения

1. Tridium, Niagara 4 Platform Guide, 12 March 2025 — Platform Daemon, Application Director, Engine Watchdog, Restart on Failure, Failure Reboot Limit:
   https://downloads.onesight.solutions/Tridium/Niagara%204%20Documents/docPlatform.pdf
2. Siemens, System Diagnostics with S7-1500 and TIA Portal, Entry ID 68011497 — diagnostics independent of cyclic user program, uniform diagnostic distribution:
   https://support.industry.siemens.com/cs/attachments/68011497/68011497_S7-1500_Diagnose_DOKU_v20_en.pdf
3. Siemens, SIMATIC S7-1500 Diagnostics Function Manual — system diagnostics and configurable reactions:
   https://support.industry.siemens.com/cs/attachments/59192926/s71500_diagnosis_function_manual_en-US_en-US.pdf
4. Siemens Industrial Edge documentation — distinction between resource health and application health:
   https://docs.industrial-operations-x.siemens.cloud/r/en-us/v26.09/industrial-edge-platform-operation-setup-operate-utilize/industrial-edge-device/utilize/global-device-health/understanding-device-health/application-health-vs.-resource-health

Важно: это архитектурное заимствование принципов и открытой документации, не копирование закрытого кода или внутренних алгоритмов производителей.

## 17. Реализационный статус DEV307 — bounded IPC writer

DEV307 реализует первую часть Phase A:
- отдельный stdin writer thread на каждый Worker;
- bounded outgoing queue по количеству (128) и суммарному объёму (4 MiB);
- non-blocking enqueue через try_send;
- send deadline, cancellation до начала записи и явные QueueFull / DeadlineExceeded;
- закрытие writer channel и join при stop; закрытие старого writer перед restart;
- тесты на не читающий stdin Worker и исчерпание byte budget.

Ограничение: если системный write уже заблокирован внутри ОС, пользовательский deadline не способен прервать его непосредственно. Для освобождения pipe требуется termination child; это должно быть проверено тестами Linux/Windows. DEV307 не закрывает end-to-end cancellation, приоритеты сообщений, lifecycle state machine, watchdog, generation fencing или OS process-tree containment.

**Статус приёмки:** исходный код и тесты добавлены; считать этап пройденным только после зелёных cargo fmt, cargo test, cargo clippy на Linux и Windows и прохождения обязательной регрессии C/Python.


## 18. Подключаемые драйверы и производительность

Обязательное архитектурное требование: добавление, обновление, отключение или удаление драйвера, использующего существующие контракты, не требует пересборки/переустановки AVIC Core. Пакет, подпись, совместимость, capabilities, staging, активация и rollback принадлежат Python Driver Manager; Rust Supervisor управляет только жизненным циклом изолированных Worker; протокол остаётся в C, KNX — утверждённое Python-исключение.

Полная спецификация: `docs/architecture/AVIC_DRIVER_PLUGIN_ARCHITECTURE_RU.md`.

Модульность не должна вставлять динамическую загрузку или лишнюю сериализацию в цикл каждой точки. Driver Manager разрешает пакет при регистрации; C выполняет протокол; Rust обеспечивает процесс/IPC; Python пакетно нормализует результаты и обновляет Point Runtime. Скорость подтверждается измерениями p50/p95/p99, throughput, CPU, RSS и очередей на Windows/Linux — отдельно для C baseline, C+IPC/Supervisor и полного пути до Point Runtime. Пороговые бюджеты устанавливаются по воспроизводимому baseline до production-ready. Пока таких измерений нет, нулевые накладные расходы не заявляются.

Это требование не означает, что plugin manager или hot update уже реализованы. Для их статуса необходимы код, документация и обязательная acceptance-матрица.


## 19. Граница ответственности для Driver Plugin Architecture

Политика пакетов и управление процессами намеренно разделены.

### Python Driver Manager отвечает за
- загрузку пакета в staging и атомарное помещение в content-addressed/версионированное хранилище;
- проверку издателя, подписи, manifest, всех package hashes, зависимостей, лицензии и разрешений;
- разрешение совместимости Driver SDK / IPC / Core;
- выбор точного установленного артефакта и формирование проверенного launch descriptor;
- install/activate/disable/remove, миграцию конфигурации, сохранение проектов/точек/истории, audit workflow и решение о rollback.

### Rust Supervisor отвечает за
- принимать только проверенный launch descriptor через аутентифицированный локальный control endpoint; не принимать произвольный путь от UI или пользователя;
- независимо проверять, что executable находится в разрешённом защищённом каталоге, является обычным файлом, не подменён после проверки и соответствует ожидаемому digest;
- проверять структурные ограничения Worker ID, аргументов, лимитов и допустимой версии IPC;
- создавать процесс в OS containment и присваивать уникальную generation;
- выполнять READY handshake и сверять фактические package ID/version, executable digest, IPC contract version и capabilities с descriptor;
- управлять quiesce/drain/stop/start/restart, watchdog, process tree, deadlines, fencing и диагностикой;
- подтверждать результат активации Driver Manager через versioned control API.

Supervisor **не** загружает, распаковывает, подписывает, лицензирует, обновляет и удаляет пакеты; не меняет конфигурацию точек; не решает, можно ли удалять используемый драйвер; не загружает C-библиотеки внутрь себя или Python Core.

### Проверенный launch descriptor

Минимально содержит:
- worker_id и driver_id;
- package_version и immutable package digest;
- абсолютный executable path внутри защищённого package store;
- executable digest;
- target OS/CPU architecture;
- IPC contract version;
- ожидаемый набор capabilities;
- resource limits и restart policy profile;
- конфигурационный revision ID (без секретов);
- launch nonce / generation binding.

Секреты и пользовательские протокольные credentials в descriptor не включаются. Они передаются отдельно через защищённый secret-delivery flow после аутентификации Worker.

### Безопасная замена версии

Supervisor предоставляет примитивы lifecycle, но не самостоятельно принимает бизнес-решение об обновлении. Driver Manager оркестрирует транзакцию:

1. проверить новую версию и совместимость до затрагивания текущей;
2. определить, допускает ли протокол/устройство параллельный запуск двух экземпляров;
3. если допускает — запустить candidate изолированно, выполнить handshake/READY и health preflight; не направлять на него рабочий трафик до commit;
4. если не допускает — выполнить quiesce/drain старого Worker, сохранить его проверенную версию и конфигурацию, затем остановить его в deadline и запустить candidate;
5. после READY и проверки версии/capabilities переключить routing/config revision атомарно на стороне Core;
6. подтвердить commit, затем завершить старое поколение, если оно ещё живо;
7. при ошибке candidate — fence candidate и вернуть предыдущую версию. Для non-parallel-safe устройства восстановление может включать краткий контролируемый перерыв связи; обещать zero-downtime нельзя.

Два Worker не могут одновременно владеть одним физическим интерфейсом, serial port, BACnet device session или другим эксклюзивным ресурсом без явного подтверждения протокольного драйвера и resource lease. Отсутствие подтверждения означает последовательную замену.

Все сообщения/результаты содержат generation и package identity. После commit Core отвергает результаты старого поколения, а Supervisor отклоняет команды, адресованные отозванной generation.

### Статус перехода DEV307 → DEV308

DEV307 оставляет прежний runtime WorkerState (Running/Exited/Stopped/RestartLimitReached) и не переводит процесс в READY по факту spawn.

В DEV308 добавлен отдельный модуль `lifecycle` с детерминированными policy primitives:
- расширенный набор lifecycle states и явный граф допустимых переходов;
- `WorkerGeneration` с монотонным увеличением и отказом при переполнении;
- `WorkerIdentity` с worker_id, driver_id, package_version, package/executable SHA-256, IPC contract version и точным набором capabilities;
- проверка формата SHA-256 и строгая сверка ожидаемой и фактической identity/capabilities для будущего READY handshake;
- unit tests на happy path/recovery, запрещённые переходы, stale generation, overflow и несовпадение identity.

Это пока чистая модель политики, а не интегрированный runtime: текущий `WorkerSupervisor::start()` ещё возвращает прежний Running, не выполняет READY handshake и не присваивает generation реальному child. Generation fencing входящих/исходящих IPC сообщений, launch descriptor verification, authenticated Core endpoint, heartbeat/watchdog, OS process containment и safe replacement остаются незавершёнными. До интеграции handshake spawn success запрещено считать READY.
