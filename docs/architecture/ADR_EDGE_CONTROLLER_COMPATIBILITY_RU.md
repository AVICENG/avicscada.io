# ADR: Совместимость AVIC с JACE-подобными edge-контроллерами

- Статус: PROPOSED — обязательное архитектурное ограничение для всех новых подсистем.
- Цель: единая инженерная модель AVIC для PC Supervisor и малоресурсных автономных контроллеров без требования переделывать проекты или ядро при переносе.
- Связанные ADR: ADR_HTML5_RUST_PYTHON_RETIREMENT_RU.md, ADR_UNIVERSAL_DRIVER_SDK_RU.md, ADR_MODULAR_RESOURCE_LIBRARIES_RU.md, ADR_USERS_AND_PUBLISHED_PAGES_RU.md, ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md.

## 1. Главный инвариант

AVIC разрабатывается для двух целевых классов:
1. PC / Server Supervisor — инженерная станция, центральное управление, большие архивы, расширенные HTML views и интеграции.
2. Edge Controller (JACE-like) — автономное исполнение одной или нескольких Station, локальный I/O, FBD, точки, команды, тревоги, расписания и локальная буферизация в ограниченных ресурсах.

Обе цели используют одну каноническую модель Project/Station/Point/FBD/Graphics/Alarm/History/Schedule и один versioned contract family. Различаются deployment profiles, допустимые capabilities и resource budgets, а не смысл модели или отдельные несовместимые инженерные системы.

Ни одна функция PC не должна становиться обязательной зависимостью для безопасного локального исполнения на Edge.

## 2. Runtime автономен от Workbench и сети

- HTML/CSS/JS Workbench — отдельный инженерный клиент, не runtime dependency.
- Edge Station Runtime не требует браузера, HTML renderer, Workbench, облака или постоянно доступного PC Supervisor.
- Потеря связи с Supervisor/Workbench не останавливает локальные FBD циклы, локальные расписания, сбор данных и локальные interlocks.
- Локальный Rust Supervisor/Agent на Edge остаётся единственным владельцем lifecycle локальных C Workers.
- Центральный PC Supervisor управляет конфигурацией/deployment/monitoring через versioned remote contract, но не управляет удалёнными процессами в обход локального Supervisor.
- Control Plane отделён от Data Plane; локальный Station Runtime и Workers не зависят от сетевого round-trip до PC.
- При потере сети команды/leases имеют явные expiry и fail-safe semantics; нельзя продолжать stale remote authority. Локальные безопасные алгоритмы имеют приоритет в соответствии с конфигурацией и safety policy.

## 3. Deployment profiles и capability negotiation

Вводятся формальные профили, как минимум:
- pc-supervisor;
- edge-controller;
- engineering-workbench (client profile; не является runtime target).

Каждый target profile объявляет:
- OS, CPU architecture, ABI, endianness и supported process model;
- доступные RAM/flash/storage, CPU budget, thread/process limits;
- supported Rust runtime features, C Worker transports и OS services;
- timer/scheduler resolution и допустимые execution periods;
- network interfaces, serial ports, hardware I/O и security facilities;
- supported persistence, TLS, certificate/key storage;
- maximum station artifact size, point count, FBD execution budget, subscriptions and history quotas;
- supported package kinds and capabilities.

Capabilities согласуются до deployment. Если station artifact или пакет превышает возможности target, deployment отклоняется до activation с точной диагностикой. Никаких скрытых fallback на Python, PC service или облако.

## 4. Station Artifact portability

- Rust Project Compiler формирует versioned, target-aware Station Artifact.
- Общая семантика Point/FBD/Command/Quality сохраняется между PC и Edge.
- Artifact содержит target constraints, contract versions, dependencies, resource estimates, required capabilities и immutable Artifact ID/Generation.
- Перенос на Edge выполняется через validate → stage → readiness → activate → confirm/rollback.
- Deployment запрещён, если любой обязательный block, driver capability, binding, security facility или storage requirement не поддерживается целевым профилем.
- Нельзя молча заменять блок, упрощать алгоритм, отбрасывать alarm/history/schedule или менять scan rate при переносе.
- Target-specific optimization допустима только при доказанной семантической эквивалентности и отдельном тесте.

## 5. FBD: descriptor не равен исполняемому блоку

Каждый FBD block package обязан раздельно объявлять:
- editor descriptor (palette icon, ports, parameters, help);
- compiler/IR contract;
- Rust execution implementation;
- supported target profiles и resource costs;
- state, determinism, timing and migration semantics.

Блок может отображаться в инженерной библиотеке, но не должен предлагаться к deployment на Edge, если его execution implementation отсутствует для edge-controller profile. Никакого исполнения произвольного кода пакета в runtime без отдельной политики подписи, ABI, sandbox и platform qualification.

Для переносимости предпочтителен стабильный typed IR с compile-time validation и ограниченным набором deterministic operations. Dynamic JIT/runtime code loading не является базовым требованием Edge и не должен быть предположен без квалификации конкретной аппаратной платформы.

## 6. SVG, HTML и Published Pages

- SVG и графические ресурсы — presentation assets; они не являются обязательной частью control runtime.
- Station Runtime не должен загружать SVG, браузерные библиотеки или HTML editor code для выполнения FBD/управления.
- Workbench может держать большую библиотеку на PC; в Edge deployment попадают только реально используемые и разрешённые assets, если target поддерживает их hosting.
- Published Pages могут обслуживаться PC Supervisor или отдельным lightweight Edge Web Host. Edge hosting — опциональная capability, не обязательная зависимость управления.
- Публикация и права остаются серверными; отсутствие web UI не влияет на local control.
- Нельзя переносить полный Engineering Workbench на Edge по умолчанию.

## 7. Resource packages и зависимости

У каждого пакета в addition к общему manifest должны быть:
- target profile compatibility matrix;
- minimum/maximum runtime contract versions;
- CPU/RAM/flash/network budget;
- package kind: declarative asset, schema/descriptor, or executable extension;
- executable extensions — отдельно подписанные, platform-specific artifacts;
- explicit dependency lock per Station Artifact.

SVG package обычно declarative asset; FBD package может включать descriptor и execution artifact; driver package включает отдельный C Worker binary per target triple и manifest. Нельзя считать один бинарный C Worker переносимым между Windows x86_64 и embedded Linux ARM без отдельной сборки/квалификации.

## 8. C Workers, serial and network I/O

- C Workers остаются отдельными protocol I/O components, которыми владеет локальный Rust Supervisor.
- Worker packages поставляются для конкретных target triples и проверяются по ABI, libc/runtime dependencies, serial API, socket API и watchdog behavior.
- BACnet/IP, BACnet MS/TP, Modbus TCP и Modbus RTU имеют отдельные resource/timing profiles; MS/TP/RTU serial timing нельзя подменять generic network assumptions.
- Bounded IPC abstraction не должен предполагать только Windows named pipes или только Linux Unix sockets; transport adapter выбирается по target profile, semantics и security остаются одинаковыми.
- Если целевая платформа не поддерживает нужную изоляцию процессов/IPC, deployment запрещается до появления квалифицированного execution model; нельзя незаметно запускать Worker внутри Station Runtime и обходить Supervisor ownership.
- Worker crash/restart не должен терять ownership fencing или создавать двойное управление физическим устройством.

## 9. Локальные данные и хранение

- Edge хранит минимально необходимое состояние для автономной работы: station config, active artifact, generation/epoch, credentials/certificates, локальные alarms и bounded history buffer.
- История имеет quotas, retention, backpressure, export/replay и flash-wear policy.
- Большие архивы, analytics и fleet-wide aggregation могут находиться на PC Supervisor, но их недоступность не должна останавливать локальный control loop.
- Journal/config updates должны быть атомарными и восстанавливаемыми после потери питания.
- Persistent state schemas версионируются; upgrade обязан иметь backup/rollback path.

## 10. Redundancy, ownership and failover

- Command Engine/authority действует локально в каждой Station; центральный Supervisor не является единственной точкой прохождения каждого hot command.
- Для пары Edge controllers поддерживается объектная/ресурсная ownership model с lease, priority arbitration, epoch/generation fencing и split-brain prevention.
- На потерю связи между контроллерами задаются deterministic ownership and safe-state rules; нельзя допускать двух активных владельцев одного output.
- Перенос worker/device ownership сопровождается fencing старого владельца, подтверждением нового владельца и отдельной проверкой физического readback.
- ACK/NACK Worker не является доказательством физического состояния выхода.
- Failover не должен зависеть от UI или PC Supervisor.

## 11. User, security and remote access

- Identity, RBAC, certificate and session contracts общие, но enforcement и credentials для локальной Edge Station доступны автономно.
- Потеря связи с центральным identity provider не должна неожиданно лишать локальный объект безопасного управления; заранее определяются cache/expiry/revocation semantics и локальный recovery.
- Public page hosting на Edge выключен по умолчанию, если не подтверждён профиль и hardening.
- Secrets никогда не входят в обычный Station Artifact, SVG/FBD packages или published page payload.
- Signed packages, secure boot/firmware chain where available, least privilege и audit обязательны по возможностям target.

## 12. Compatibility and qualification matrix

Каждая версия AVIC публикует matrix:
- AVIC Core/Station Artifact contract version;
- Rust Supervisor/Station Runtime version;
- C Worker SDK/IPC version and target triple;
- resource package compatibility;
- supported CPU/OS/ABI profiles;
- required RAM/flash/CPU/storage budgets;
- supported protocols and serial interfaces;
- supported security/authentication features;
- migration/rollback guarantees.

CI и release qualification должны собирать и тестировать как минимум PC Windows, PC Linux и каждый реально поддерживаемый Edge target. Нельзя объявлять Edge target supported без hardware-in-loop tests для timing, watchdog, serial I/O, restart, power loss, storage exhaustion and network partition.

## 13. Architecture gates

Любое изменение Rust Core, SDK, FBD, driver, library, security, page publication или deployment должно ответить:
1. Не добавляет ли оно обязательную зависимость от Workbench/PC/cloud?
2. Работает ли локально при потере связи?
3. Есть ли resource estimate и target profile compatibility?
4. Не требует ли оно unsupported OS/ABI/process/IPC feature?
5. Проверены ли stage/activate/rollback и generation fencing?
6. Не нарушены ли local command ownership, lease, arbitration, interlock и physical readback?
7. Есть ли PC Windows + PC Linux + qualified Edge test evidence?

## 14. Статус

SPECIFIED: требования к совместимости PC/Edge в этом ADR.
IMPLEMENTED / TESTED / ACCEPTED: не заявляются. До подтверждения реального target hardware и HIL испытаний ни один embedded target не объявляется поддерживаемым.
