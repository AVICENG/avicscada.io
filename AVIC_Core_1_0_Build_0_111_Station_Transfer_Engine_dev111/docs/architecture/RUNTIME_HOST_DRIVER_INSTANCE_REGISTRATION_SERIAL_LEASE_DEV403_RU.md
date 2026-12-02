# DEV403 — контракт регистрации DriverInstance и владения Serial Lease

**Статус:** SPECIFIED / DESCRIPTOR PARSER IMPLEMENTED / HOST REGISTRATION NOT IMPLEMENTED  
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

В `driver_instance.rs` реализованы parser instance descriptor и отдельный `DriverConfigSchema`: schema задаёт точный набор ключей и тип каждого поля (`String`, `Boolean`, `UnsignedInteger`, `Number`, `Object`, `Array`), отвергает неизвестные/отсутствующие поля, неверные типы, несовпадение версии и secret-like schema keys. Добавлены unit tests для точного совпадения, type coercion, schema version и secret-key rejection. Это пока изолированный валидатор: `WorkerRegistry` ещё не хранит `WorkerProfile`, не загружает schemas, а Host Control не вызывает `DriverConfigSchema::validate`. На HEAD `97e27d0cedeac58b6dba87e8f59dfe5485c59b24` проверены исходники `worker_registry.rs`, `host_control.rs` и `host_control_runtime.rs`: текущий trusted registry — статический inventory, Host Control v2 запускает/останавливает только заранее зарегистрированный `worker_id`. Dynamic instance table и сборка `WorkerSpec` из профиля отсутствуют. Компиляция и тесты на exact HEAD не подтверждены.

Реализация immutable profile map и его загрузки из trusted registry, dynamic instance table, Host registration API, Rust serial lease, Core migration и Data Plane handoff не выполнена. Modbus TCP/RTU и BACnet/IP остаются NOT ACCEPTED. BACnet MS/TP остаётся NOT OPERATIONAL.

Нельзя:
- удалять Python serial lease до готовности Rust lease и атомарного handoff;
- включать Python subprocess fallback в production;
- принимать произвольные executable/config параметры от Core;
- объявлять Modbus/BACnet production-ready по одним unit/simulator tests;
- считать текущий документ реализацией или прохождением CI.

**Exit criteria DEV403:** immutable profile authorization + dynamic registration/start/stop/unregister в Host; Rust serial lease; реализация шагов 1–5; exact-HEAD Windows/Linux CI; fault-injection matrix без незакрытых lease/process ownership состояний. Descriptor parser сам по себе exit criteria не закрывает. Отдельные protocol/Data Plane/hardware gates остаются обязательными после DEV403.
