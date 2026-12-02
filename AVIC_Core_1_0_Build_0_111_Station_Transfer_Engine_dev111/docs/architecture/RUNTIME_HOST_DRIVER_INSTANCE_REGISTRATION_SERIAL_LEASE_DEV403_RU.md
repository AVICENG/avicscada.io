# DEV403 — контракт регистрации DriverInstance и владения Serial Lease

**Статус:** SPECIFIED / DESCRIPTOR PARSER + TRUSTED PROFILE REGISTRY IMPLEMENTED / DYNAMIC HOST REGISTRATION NOT IMPLEMENTED  
**Ветка:** `feature/c-native-workers-next-wave-dev353b`  
**Базовый HEAD проверки:** `97e27d0cedeac58b6dba87e8f59dfe5485c59b24`  
**PR:** #124 (Draft)

Этот документ фиксирует безопасную границу между Python AVIC Core и Rust Runtime Host для динамически создаваемых экземпляров Modbus/BACnet. Он не объявляет интеграцию реализованной и не разрешает включать production-путь до выполнения перечисленных тестов.

## 1. Фактическое состояние на базовом HEAD

- `WorkerRegistry::load` загружает защищённый реестр при старте Runtime Host; файл привязан к SHA-256, executable разрешается внутри `worker_root`, проверяются digest, scope, identity, capabilities, конфигурация и политика restart.
- Host Control v2 принимает только `start_worker(worker_id)` и `stop_worker(worker_id)`. Клиент не может передать executable, arguments, digest или произвольный scope.
- `WorkerRegistry` индексирует статические записи по `id` (`get(id)`) и не содержит отдельного `profile_id`, immutable profile abstraction или операции динамической регистрации DriverInstance.
- `HostControlRequest` v2 имеет только `start_worker(worker_id)` / `stop_worker(worker_id)`. Dispatcher выполняет их на единственном owner-thread; `start_worker` получает `WorkerSpec` из статического `WorkerRegistry`. Операций `register_instance`, `start_instance`, `stop_instance`, `unregister_instance` нет.
- `DriverInstanceDescriptor::parse` реализован и экспортирован. Дополнительно реализован `DriverConfigSchema`: exact-key schema с version check и строгой проверкой JSON primitive/container types без coercion. Schema можно создать только из доверенной Host-side конфигурации; она пока не загружается из `WorkerRegistry` и не вызывается Host Control.
- `WorkerRegistry` проверяет executable hash при загрузке реестра, но динамическое сопоставление `profile_id → trusted WorkerSpec template` не реализовано.
- Python DriverManager динамически создаёт DriverInstance и пока содержит Python-owned `SerialPortLease`; production lifecycle ещё не передан полностью Rust Supervisor.
- Следовательно, прямое преобразование Python DriverInstance в произвольный `WorkerSpec` или передача executable/configuration через IPC является недопустимым обходом текущей модели доверия.

## 2. Модель доверия: Profile отдельно, Instance отдельно

### 2.1 Immutable Worker Profile

До запуска Runtime Host защищённый, service-pinned registry должен содержать заранее утверждённые профили, как минимум:

- `profile_id` и `driver_id` (например, `modbus-tcp`, `modbus-rtu`, `bacnet-ip`, `bacnet-mstp`);
- runtime profile `native_c`;
- canonical executable внутри защищённого worker root и ожидаемый SHA-256;
- разрешённые IPC contract/capabilities;
- schema/version конфигурации и ограничения параметров;
- политику restart/resource limits;
- требования к ресурсам (например, serial transport для RTU/MS/TP).

Профиль не изменяется запросом Core. Обновление бинарника/профиля выполняется доверенным deployment/install процессом при остановленном Host и с повторной проверкой digest.

### 2.2 Dynamic DriverInstance Registration

Новый Host Control mutation должен ссылаться только на существующий `profile_id` и передавать ограниченный instance descriptor:

- `driver_instance_id` (UUID);
- `profile_id`;
- `installation_id/project_id/station_id`;
- `generation` (строго положительный монотонный generation для данного instance);
- `config_schema_version` и ограниченный `config`;
- ссылки на SecretStore, но не сами секреты;
- resource request, допускающий только ресурсы, разрешённые профилем.

Host самостоятельно формирует `WorkerSpec` из immutable profile и проверенного instance descriptor. Запрос не может задавать executable path, args, digest, capabilities, restart policy, process flags, environment, DLL search path или произвольный WorkerScope.

Обязательные проверки Host до принятия регистрации:

1. Аутентифицированный Core peer соответствует ACL текущей установки.
2. Все идентификаторы и scope валидны; installation совпадает с Host installation.
3. `driver_instance_id` не занят другим активным/зарегистрированным экземпляром.
4. `profile_id` существует и разрешён для данной установки.
5. Generation не меньше последнего принятого значения и не может быть переиспользован после revoke/stop.
6. Конфигурация проходит строгую versioned schema validation, bounded size/depth и secret-key rejection.
7. Каждая capability запрашивается из allowlist профиля; Core не может расширить права Worker.
8. Повторный идентичный request_id/idempotency key возвращает прежний результат; конфликтующий replay отклоняется.
9. Регистрация и последующий start имеют отдельные состояния; START не считается успешным до полного READY/configure/RUNNING handshake.

Рекомендуемая семантика регистрации: `register_instance` создаёт Host-owned запись без запуска процесса; `start_instance` запускает только зарегистрированную запись; `stop_instance` останавливает её через нормативный STOP v1; `unregister_instance` разрешён только после STOPPED и подтверждённого reap. Все операции ограничены bounded очередью Host Control.

## 3. Serial Lease — ресурс Supervisor, а не Python

Для Modbus RTU и BACnet MS/TP serial lease является эксклюзивным OS resource ownership, а не только записью в таблице или lock-файлом.

### 3.1 Нормативный lifecycle

1. Host валидирует профиль, serial config и generation.
2. Supervisor получает serial lease до создания Worker process.
3. Lease связывается с installation, driver_instance_id, worker_id, generation, нормализованным endpoint и lifecycle attempt.
4. Только после успешного lease acquisition разрешён spawn.
5. Lease остаётся у Supervisor на всём протяжении STARTING/RUNNING/STOPPING/QUARANTINED.
6. При STOP Supervisor посылает STOP v1, проверяет ACK, закрывает управляющий канал, дренирует stdout до EOF и выполняет bounded OS reap.
7. Lease освобождается только после подтверждённого завершения/reap процесса и очистки всех принадлежащих ему handles.
8. Если ACK потерян, containment/reap не подтверждён или cleanup завершился ошибкой, Worker остаётся Quarantined, а lease не передаётся другому экземпляру.
9. После аварии Host следующий epoch должен восстановить/проверить фактическое состояние OS handles/process tree до выдачи конфликтующего lease. Нельзя считать lease свободным только из-за исчезновения записи в памяти.

### 3.2 Platform requirements

- Linux: эксклюзивное открытие serial device с корректными flags, проверка device identity и устойчивое владение file descriptor в Supervisor; дополнительно защита от гонок device-node replacement и hot-unplug.
- Windows: эксклюзивное открытие COM device с share mode, исключающим второе открытие, проверка handle/device identity и корректное закрытие после reap.
- Нормализация COM/tty должна быть платформенно-специфичной и детерминированной. Строковое сравнение путей не доказывает идентичность устройства.
- USB serial reconnect/device renumbering, access denied, busy port, unplug during transaction и Host crash должны иметь отдельные тесты.
- Lock-file не является достаточным доказательством эксклюзивного владения физическим COM/tty.

### 3.3 Запрещённые переходы

- Python DriverManager не открывает serial port и не удерживает lease в production lifecycle.
- Worker не может самостоятельно снять или передать lease.
- Нельзя освобождать lease после STOP ACK без подтверждённого reap.
- Нельзя выдавать lease второму Worker, пока первый находится в Quarantined или его процесс/handle ownership не разрешён.
- Нельзя автоматически переиспользовать generation после failed start/partial spawn.

## 4. Разделение control/data plane и команд

- Host Control используется только для регистрации, start/stop/status и управления lease.
- Telemetry идёт напрямую из C Worker в Rust Station Runtime по Worker Data Plane v1; Supervisor не является транзитным маршрутизатором данных.
- Команды на оборудование проходят через Command Gateway/Engine, ownership/lease, arbitration/fencing, generation, quality и interlock. Worker не получает обходного command path.
- IPC ACK и protocol ACK не равны физическому readback. STOP ACK не равен process exit/reap.
- Artifact ID/Generation должны совпадать между deployed Station artifacts, Host registration, Worker scope и Data Plane admission.

## 5. Обязательные acceptance tests

### Host Control / registration
- unknown profile, изменённый digest и запрещённая capability;
- попытка передать executable/path/args/hash/env/process options;
- malformed/oversized/deep config, secret fields и неверная schema version;
- duplicate instance ID, conflicting registration, stale/replayed generation;
- duplicate idempotency key, timeout после commit и повтор запроса;
- Core disconnect/restart, Host restart и конкурентные регистрации;
- scope mismatch и cross-installation registration.

### Serial lease
- два разных instance одновременно запрашивают один физический COM/tty;
- нормализованные aliases одного устройства;
- разные устройства и разные поколения;
- partial spawn failure после lease acquisition;
- потерянный STOP ACK, ранний exit, поздний duplicate ACK;
- containment failure, reap timeout, Quarantined retention;
- Host crash/restart, hot-unplug/replug и device identity change;
- Windows exclusive handle и Linux exclusive device ownership.

### Cross-platform
Все тесты выполняются на Linux и Windows. Unit/mock тесты не заменяют OS-level acceptance на реальном serial hardware. Аппаратные тесты отдельно фиксируют модель адаптера, драйвер ОС, COM/tty path, baud/parity/stop bits, RS-485 direction control и длительность soak.

## 6. Порядок реализации

1. Выделить в существующем `WorkerRegistry` immutable `WorkerProfile` слой, не создавая второй независимый источник executable trust; ввести `profile_id`, schema version и точную profile-specific config validation. Существующий static worker inventory сохранить как отдельный режим совместимости до миграции.
2. Host-side instance table с ключом `(installation_id, station_id, driver_instance_id)`, монотонным generation и уникальным внутренним Worker ID; определить durable/idempotent semantics и restart recovery до включения мутаций.
3. Host Control v3 или явно согласованный version bump с register/start/stop/unregister и idempotency.
4. Rust Supervisor-owned serial lease abstraction с отдельными Windows/Linux backend и crash/recovery semantics.
5. Lifecycle transaction: lease acquire → spawn → READY/configure/RUNNING; STOP v1 → EOF drain → bounded reap → lease release.
6. Python UDS и Windows named-pipe clients; Core получает только профиль/instance API и больше не владеет процессами или serial handles.
7. Миграция Modbus TCP, Modbus RTU, BACnet/IP; BACnet MS/TP остаётся отдельным Worker и отдельным hardware gate.
8. Direct Worker Data Plane v1 integration, fault injection, Windows/Linux CI и physical bus acceptance.

## 7. Статус и запреты на readiness claims

**Architecture Gate invariant:** текущая реализация descriptor parser и trusted profile registry does not create a dynamic WorkerSpec; сборка WorkerSpec из instance descriptor разрешена только после реализации Host-owned profile binding и dynamic registration.


В `driver_instance.rs` реализованы parser instance descriptor и отдельный `DriverConfigSchema`: schema задаёт точный набор ключей и тип каждого поля (`String`, `Boolean`, `UnsignedInteger`, `Number`, `Object`, `Array`), отвергает неизвестные/отсутствующие поля, неверные типы, несовпадение версии и secret-like schema keys. Добавлены unit tests для точного совпадения, type coercion, schema version и secret-key rejection. Это пока изолированный валидатор: `WorkerRegistry` ещё не хранит `WorkerProfile`, не загружает schemas, а Host Control не вызывает `DriverConfigSchema::validate`. На HEAD `97e27d0cedeac58b6dba87e8f59dfe5485c59b24` проверены исходники `worker_registry.rs`, `host_control.rs` и `host_control_runtime.rs`: текущий trusted registry — статический inventory, Host Control v2 запускает/останавливает только заранее зарегистрированный `worker_id`. Dynamic instance table и сборка `WorkerSpec` из профиля отсутствуют. Компиляция и тесты на exact HEAD не подтверждены.

Реализация immutable profile map и его загрузки из trusted registry, dynamic instance table, Host registration API, Rust serial lease, Core migration и Data Plane handoff не выполнена. Modbus TCP/RTU и BACnet/IP остаются NOT ACCEPTED. BACnet MS/TP остаётся NOT OPERATIONAL.

Нельзя:
- удалять Python serial lease до готовности Rust lease и атомарного handoff;
- включать Python subprocess fallback в production;
- принимать произвольные executable/config параметры от Core;
- объявлять Modbus/BACnet production-ready по одним unit/simulator tests;
- считать текущий документ реализацией или прохождением CI.

**Exit criteria DEV403:** immutable profile authorization + dynamic registration/start/stop/unregister в Host; Rust serial lease; реализация шагов 1–5; exact-HEAD Windows/Linux CI; fault-injection matrix без незакрытых lease/process ownership состояний. Descriptor parser сам по себе exit criteria не закрывает. Отдельные protocol/Data Plane/hardware gates остаются обязательными после DEV403.


## DEV404 — Immutable Worker Profile в service-pinned registry

**Точный базовый HEAD:** `6a051798adcf1e3015eeb5bd1fcc4efa34f93ac3`  
**Изменения:** commits `950831e27c046b7e9161e40f950921b74d43f2e4`, `9bffba37c31fd77c57c3c0d43ce8d71b9a2d38d4`, `c05604864007fd30eccbf5ca30bd43ecc3ccda3d`.

### Реализовано

- Worker Registry version 2 сохраняет прежний набор статических trusted Worker templates и добавляет отдельный массив `profiles`. Version 1 продолжает читаться в legacy-режиме без dynamic profiles.
- Каждая запись profile содержит только `profile_id`, `template_worker_id`, `driver_id`, `config_schema_version` и trusted `config_schema`. Исполняемый путь, SHA-256, args, capabilities, restart policy и environment не копируются из запроса Core.
- Profile ID проверяется на уникальность; ссылка на template обязана разрешаться в загруженный Worker Registry; template должен быть `native_c`; заявленный `driver_id` должен совпадать с identity template.
- Schema создаётся только при загрузке service-pinned registry через `DriverConfigSchema::new`. Проверяются точные ключи, версия и JSON-типы без coercion. Секретоподобные имена полей запрещаются существующим schema validator.
- `WorkerProfile::validate_instance` привязывает descriptor к точному profile ID и проверяет его config против schema профиля.
- Добавлены Linux registry fixture tests: успешная загрузка/валидация; неизвестный template; несовпадающий driver ID; повторный profile ID; secret schema field; чужой profile ID; несовпадающая schema version.

### Границы и открытые риски

- Это **только trusted profile lookup/schema gate**. Он не создаёт динамический WorkerSpec, не формирует новый WorkerScope/Worker UUID, не регистрирует DriverInstance в Supervisor и не запускает процесс.
- Worker template пока содержит исходные scope/identity instance-level значения. До динамического старта потребуется отдельный Host-only builder, который создаёт новый уникальный Worker ID и согласованно переписывает scope + identity, сохраняя executable/hash/args/capabilities/restart исключительно от template.
- Host Control v2 по-прежнему принимает только `start_worker(worker_id)` / `stop_worker(worker_id)`. API register/start/stop/unregister instance не добавлен.
- Config schema сейчас проверяет верхнеуровневый тип Object/Array, но не описывает вложенные поля, numeric ranges, enums или optional/default semantics. Не трактовать это как полную инженерную валидацию протокольной конфигурации.
- Version 1 registry намеренно не создаёт профили. Dynamic registration требует явно развёрнутого version 2 registry, подписанного/pinned служебным процессом.
- Windows/Linux exact-head CI, runtime Host integration, serial lease и hardware acceptance остаются обязательными отдельными gates.

**Статус DEV404:** IMPLEMENTED (trusted profile registry + schema binding) / NOT TESTED ON EXACT HEAD YET / NOT ACCEPTED. PR #124 остаётся Draft.


## DEV405 — Host-side PreparedWorkerInstance и разделение Generation

**Базовый HEAD:** `212be0324c307c45b8704f9ea30216646e829506`  
**Изменение кода:** `9136cb8164e41dc819d1858da0692e98b4fbabd0`.

### Реализовано в исходниках

- Добавлен `WorkerRegistry::prepare_instance`: descriptor разрешается только через загруженный trusted `WorkerProfile`; неизвестный профиль отклоняется.
- Host клонирует launch template и сохраняет неизменными executable path, SHA-256, args, capabilities, package identity и restart policy.
- Из descriptor Host формирует новый installation/project/station/driver-instance scope и согласованный новый внутренний Worker UUID в `WorkerSpec.id`, `WorkerScope.worker_id` и `WorkerIdentity.worker_id`.
- Конфигурация экземпляра передаётся только после точной schema validation профиля.
- В `PreparedWorkerInstance` отдельно сохраняется `artifact_generation`. Он не записывается в runtime Worker Generation: последняя по-прежнему выделяется только `WorkerSupervisor::start` из Supervisor Epoch и счётчика процесса.
- UUID детерминирован для комбинации installation/project/station/driver-instance/artifact generation. Повтор одного descriptor даёт тот же ID; новая Artifact Generation даёт другой ID.
- Добавлены тесты на сохранение доверенных launch-полей, согласованность scope/identity, стабильность ID, смену ID при новой Artifact Generation и отказ неизвестному профилю.

### Что НЕ реализовано

- `PreparedWorkerInstance` пока не регистрируется в таблице Supervisor и не запускается автоматически.
- Нет durable instance table, idempotency key, stale-generation compare-and-swap и recovery semantics.
- Host Control register/start/stop/unregister API не добавлен; текущий v2 остаётся static-worker API.
- Не реализован Rust-owned Serial Lease; Python lifecycle/serial fallback не удалять.
- Нельзя считать подготовленный WorkerSpec подтверждением запуска, READY, lease ownership или Data Plane admission.

**Статус DEV405:** IMPLEMENTED (Host-side trusted preparation + Generation separation) / EXACT-HEAD CI PENDING / NOT ACCEPTED. PR #124 остаётся Draft.


---

## DEV407 — поправка фактического состояния на HEAD bd7f8574a2ecc544ba5b0a49eb7ca2be2b51d207

Этот раздел supersedes устаревшие утверждения о том, что WorkerProfile и trusted profile mapping ещё не реализованы.

### Уже реализовано в Rust

- `WorkerProfile` — immutable профиль с `profile_id`, `template_worker_id`, `driver_id` и `DriverConfigSchema`.
- Version 2 trusted registry загружает до 256 профилей из service-pinned файла, проверяет exact keys, уникальность ID, ссылку на существующий Native C template, совпадение `driver_id` с подписанной identity template и schema version.
- Schema имеет точный набор полей и типы `string/boolean/unsigned_integer/number/object/array`; secret-like schema keys отвергаются.
- `WorkerProfile::validate_instance` связывает descriptor с выбранным профилем и валидирует schema.
- `WorkerRegistry::prepare_instance` строит `WorkerSpec` из trusted template, локально выводит Worker ID и scope, копирует только проверенную instance config; executable, digest, args, identity, capabilities и restart policy остаются от trusted template.
- Artifact generation отделена от process generation Supervisor. Новый generation выводит новый deterministic Worker ID.
- Unit tests проверяют trusted template binding, точную schema, повторяемость ID для одного descriptor, новый ID для следующего generation, unknown profile и schema mismatch.

### Что всё ещё НЕ реализовано

- Host Control остаётся v2: только статические `start_worker(worker_id)` / `stop_worker(worker_id)`. Dynamic `register_instance/start_instance/stop_instance/unregister_instance` отсутствуют.
- `prepare_instance` пока является подготовкой доверенного `WorkerSpec`, а не регистрацией/запуском живого DriverInstance.
- Нет Host-owned instance table с durable idempotency, duplicate/replay rejection и generation ledger, переживающего restart.
- Нет интеграции dynamic instance table с единственным Supervisor owner-thread и recovery/epoch fencing.
- Нет Rust-owned Serial Lease backend для Linux и Windows. Python SerialPortLease не считается допустимым production authority.
- Нет lifecycle transaction lease → spawn → READY/configure/RUNNING → STOP/ACK → EOF → bounded reap → lease release.
- Нет подтверждённой миграции Modbus RTU и BACnet MS/TP на Supervisor-owned COM/TTY handles.

### Приёмка на текущем HEAD

PR #124 остаётся Draft. Для HEAD `bd7f8574a2ecc544ba5b0a49eb7ca2be2b51d207` запущены Architecture Gate, Rust Supervisor CI, BACnet/IP CI, BACnet MS/TP foundation CI, Worker Data Plane CI и AVIC Core CI. На момент записи jobs queued/pending; это не pass и не основание объявлять интеграцию принятой.

### Следующая реализация

Следующий кодовый этап — Host-owned Dynamic Instance Table внутри существующего dispatcher owner-thread. До включения Host Control mutations должны быть реализованы durable generation/idempotency semantics и восстановление состояния после epoch change. Не добавлять динамические start/stop команды поверх одной лишь in-memory map. После этого — platform-specific Rust Serial Lease и транзакционный lifecycle.

---

## DEV406 — Host-owned Instance Table и защита Artifact Generation

**Изменения кода:** `ce4f13f3485e34a9146a011d7f7b1c670d3968f5`, `9884792ba7693f583c69fcef29e3c7e396e75a23`, `0af6b2d3a73fc5e2779a1707ae6b896452027dfd`.

### Реализовано в исходниках

- Добавлен отдельный `host_instance_table.rs`; таблица индексирует экземпляр по `(installation_id, project_id, station_id, driver_instance_id)`. Project ID является частью identity key, scope и descriptor digest; разные проекты не могут затронуть lifecycle друг друга.
- Публичная операция регистрации принимает только `DriverInstanceDescriptor` и trusted `WorkerRegistry`; executable, args, digest, capabilities и restart policy от вызывающей стороны не принимаются.
- Exact replay одного descriptor и Artifact Generation возвращает тот же Worker ID как `IdempotentReplay`.
- Тот же Generation с изменённым содержимым descriptor отклоняется как `SameGenerationConflict`; меньший Generation — `StaleGeneration`.
- Более высокий Generation не заменяет текущую запись, пока предыдущая не переведена в `Stopped`.
- `Quarantined` нельзя unregister; unregister разрешён только после `Stopped`. После unregister сохраняется high-water Generation tombstone, поэтому старый descriptor не может воскресить экземпляр.
- Мутации таблицы требуют `&mut self`; нормативный контракт — вызовы только из единственного Host Control owner-thread. Отдельная shared mutable ссылка между клиентскими потоками не предоставляется.
- Добавлены unit tests для exact replay, same-generation conflict, stale Generation, блокировки следующего Generation до STOPPED, quarantine/unregister и tombstone.

### Ограничения и запреты

- Это **in-memory table**, не durable ledger. После аварийного перезапуска Host таблица сама по себе не восстанавливается и не доказывает отсутствие replay. До durable journal/snapshot + fsync/atomic replace + recovery validation нельзя включать production registration.
- Таблица пока не подключена к `HostControlRuntime` dispatcher и не добавляет Host Control register/start/stop/unregister API. DEV406 — изолированный Host-side state machine, не live process registration.
- Переход в `Stopped` пока является внутренним состоянием таблицы; его нельзя вызывать на основании одного STOP ACK. Интеграция обязана подтверждать EOF, OS process identity и bounded reap прежде, чем освобождать instance/serial ownership.
- Нет Serial Lease, durable idempotency request journal, crash recovery, generation CAS через рестарт, Windows/Linux exact-HEAD CI и аппаратной приёмки.
- Unit tests в исходнике добавлены, но до выполнения exact-HEAD CI их статус — **NOT RUN / NOT VERIFIED**.

**Статус DEV406:** IMPLEMENTED (in-memory Host instance state machine + replay/generation guards) / EXACT-HEAD CI PENDING / NOT ACCEPTED. PR #124 остаётся Draft.


---

## DEV407 — Durable Host Artifact-Generation Ledger и recovery fencing

**Изменения кода:** `f53f52d9144480226a034f8d9407e34e2d838607`, `d5b03e59c9c36dc78c7a109fabf7c7f519d91aba`, `7874ac6a5b83b0977a967fc93250fe58af8b7edd`.

### Реализовано в исходниках

- Добавлен `host_generation_ledger.rs`: append-only журнал Artifact Generation и состояния DriverInstance. Ledger key также включает `installation_id + project_id + station_id + driver_instance_id`, согласованно с HostInstanceTable.
- Эксклюзивная межпроцессная блокировка через `fs2`; второй writer получает `LockUnavailable`.
- Ограничения размера журнала 16 MiB и записи 64 KiB.
- Каждая запись имеет последовательный номер и SHA-256 checksum; recovery проверяет checksum, порядок sequence, Generation, digest и допустимость переходов состояния.
- Успешная запись подтверждается только после `write_all + sync_all`. Ошибка append/sync переводит открытый экземпляр ledger в `Poisoned`; дальнейшие мутации запрещены.
- При восстановлении обрезается только незавершённый последний фрагмент без завершающего newline. Полная запись с неверным JSON/checksum/state отклоняется fail-closed.
- Generation high-water сохраняется после unregister; повторная регистрация старого или равного Generation отвергается.
- При открытии прежние `Prepared/Active` переводятся в `Quarantined` и этот переход также синхронно записывается. Новый Host не считает прежний процесс живым без отдельной проверки OS process identity/reap.
- Добавлены тесты на reopen, idempotent replay, конфликт digest, stale Generation, запрет следующего Generation до STOPPED, tombstone, повреждённую запись, torn tail и эксклюзивный lock.

### Точная граница готовности

- Поддерживаемые целевые ОС и проверка переносимости: Windows и Linux; это требование к реализации и CI, а не утверждение о завершённой аппаратной приёмке.

- Добавлены `HostInstanceTable::register_durable`, `transition_durable` и `unregister_durable`: сначала фиксируют изменение в ledger через `sync_all`, затем отражают его в in-memory таблице. После reopen exact replay может восстановить trusted prepared template в сохранённое ledger-состояние (после аварийного рестарта — Quarantined).
- DEV408 подключил регистрацию к единственному Host Control dispatcher owner-thread: `register_driver_instance` в Host Control v2 принимает только строгий `DriverInstanceDescriptor`, разрешает профиль через trusted `WorkerRegistry` и вызывает `register_durable` с удерживаемым owner-thread ledger. Внешний caller не передаёт executable path, args, hash, capabilities или `WorkerSpec`.
- Ответ регистрации возвращает disposition, Worker ID и Artifact Generation; Runtime Worker Generation явно остаётся за Supervisor и назначается только при последующем старте.
- Регистрация не запускает процесс. Dynamic start/stop, process identity/reap evidence, lifecycle transitions через Supervisor и serial lease пока не предоставлены этим endpoint.
- Если durable append/sync переводит ledger в `Poisoned`, owner-thread сначала возвращает ошибку текущему запросу, затем сигнализирует fail-closed shutdown и уничтожает Supervisor на его owner-thread; новые команды после повреждения durable state не продолжаются.
- Он хранит Generation, digest и lifecycle metadata, но не восстанавливает исполняемый `PreparedWorkerInstance`, process handle, Supervisor runtime generation, serial handle/lease или подтверждение OS reap.
- SHA-256 checksum обнаруживает случайное повреждение, но не является MAC/подписью и не защищает от злоумышленника, который может переписать файл и пересчитать checksum. Защита файла/каталога ACL и deployment trust boundary обязательны.
- Unix directory entry синхронизируется после создания файла. На Windows `sync_all` файла не доказывает power-loss durability directory metadata на всех файловых системах; требуется отдельная Windows crash/power-loss acceptance.
- Torn-tail truncation — восстановление только незавершённой последней записи. Повреждение полной записи или header не исправляется автоматически.
- Нет snapshot/compaction/rotation; при достижении 16 MiB ledger прекращает принимать записи. Ротация не должна добавляться без отдельного crash-safe протокола.
- Unit tests добавлены, но exact-HEAD Rust CI и Windows/Linux выполнение не подтверждены. Не объявлять тесты пройденными.

**Статус DEV407:** IMPLEMENTED (durable generation journal + HostInstanceTable durable mutation methods + conservative recovery fencing).

## DEV408 — Host Control owner-thread durable DriverInstance registration

- Добавлена операция Host Control v2 `register_driver_instance` с единственным полем `descriptor`.
- Descriptor повторно валидируется строгим парсером; неизвестные поля, в том числе попытки передать executable, отклоняются.
- Dispatcher передаёт запрос в `dispatch_with_instance_state`; единственный owner-thread использует принадлежащие ему `HostInstanceTable` и `HostGenerationLedger`.
- Durable registration выполняет trusted profile resolution, append+sync ledger и только затем обновляет in-memory instance table. Повтор после перезапуска восстанавливает состояние из ledger; прежний процесс не считается живым.
- Добавлены parser tests на успешный v2 descriptor, запрет v1 и запрет injected executable; owner-dispatch negative test подтверждает, что неизвестный trusted profile отклоняется и не создаёт Worker.
- Добавлен end-to-end test с настоящим digest-pinned registry/profile: Host Control регистрирует экземпляр через owner dispatch, durable Generation переживает reopen, exact replay восстанавливает `Quarantined` и не запускает старый процесс. Architecture Gate проверяет этот путь.

**Границы DEV408:** endpoint только регистрирует и резервирует DriverInstance. Он не запускает Worker, не меняет lifecycle в обход Supervisor, не считает STOP ACK доказательством reap и не освобождает serial lease. Динамические start/stop и подтверждённые process lifecycle transitions остаются следующими отдельными воротами.

**Статус DEV408:** IMPLEMENTED IN SOURCE / EXACT-HEAD CI PENDING / WINDOWS+LINUX TESTS PENDING / NOT ACCEPTED. PR #124 остаётся Draft.


## DEV411 — Fail-closed контракт запуска зарегистрированного DriverInstance

- Host Control v2 получил отдельную операцию `start_driver_instance`; запрос адресует только scope-ключ `installation_id/project_id/station_id/driver_instance_id`.
- Parser требует ровно эти четыре поля, ограничивает длину и набор символов идентификаторов; caller не может передать executable, args, WorkerSpec, hash или runtime generation.
- Операция намеренно завершается `driver_instance_start_requires_verified_process_lifecycle`: она пока **не вызывает spawn**, не переводит запись в `Active` и не назначает generation.
- Это fail-closed reservation контракта, а не реализация dynamic start. Причина: текущие Supervisor APIs дают отдельные start/status/runtime-binding/process-identity/STOP/reap примитивы, но Host Control пока не связывает их в одну атомарную durable lifecycle transaction для DriverInstance.
- Для включения запуска требуется owner-thread transaction: найти только durable `Prepared`; запустить trusted prepared spec; дождаться подтверждённого Worker READY; получить Supervisor-owned runtime generation + process identity; durable commit `Active` только после этих доказательств. Ошибка/timeout/частичный spawn — quarantine + bounded cleanup.
- Для остановки: точный STOP v1 ACK сам по себе недостаточен; durable `Stopped` и освобождение ресурсов допускаются только после подтверждённого EOF, проверки process identity, OS exit и bounded reap. При недостатке доказательств — Quarantined.
- Добавлен parser regression test на scope-only payload, запрет injected executable и запрет операции в Host Control v1.

**Статус DEV411:** SPECIFIED / FAIL-CLOSED START OPERATION IMPLEMENTED / DYNAMIC START NOT IMPLEMENTED / EXACT-HEAD CI PENDING / NOT ACCEPTED. PR #124 остаётся Draft.
