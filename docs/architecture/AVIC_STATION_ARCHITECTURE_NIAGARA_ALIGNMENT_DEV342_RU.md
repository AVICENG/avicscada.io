# ADR-DEV342 — Единая AVIC Station Architecture по модели Niagara

Статус: Proposed — целевое архитектурное направление для последующей реализации и проверки коллизий.
Дата: 2026-11-30.

## 1. Решение

AVIC принимает архитектурный принцип Niagara Station: единая инженерная модель станции и единая модель исполняемых компонентов, которые могут работать на разных поддерживаемых Host-платформах.

Одна AVIC Station должна разворачиваться:
- на сервере AVIC SCADA (server/supervisory station);
- на собственном AVIC Controller (embedded/controller station);
- на другой AVIC Station в распределённой системе.

Workbench остаётся общей инженерной средой. Инженер создаёт проект один раз, а Deployment/Execution Manager выбирает и проверяет целевую платформу. Место исполнения — свойство deployment/assignment, а не отдельная разновидность FBD-документа.

Это не означает, что любая схема автоматически совместима с любым устройством. Перед публикацией проверяются capabilities, версии Runtime, поддерживаемые блоки, драйверы, ресурсы, I/O bindings, циклы и политика безопасности.

## 2. Термины и разделение ролей

| Термин | Ответственность |
|---|---|
| AVIC Workbench | Редактирование Station, FBD, графики, точек, драйверов и инженерных операций |
| AVIC Station | Переносимая конфигурация приложения: компоненты, свойства, связи, точки, графика, расписания и политики |
| Station Runtime | Исполняет приложение Station на конкретном Host |
| Host | Сервер или контроллер, на котором размещён Station Runtime |
| AVIC SCADA | Серверная роль: операторские рабочие места, архивы, аналитика, общая диспетчеризация и возможность исполнять собственные Station |
| AVIC Controller | Встроенная роль: локальные драйверы, I/O и автономное выполнение Station |
| Rust Supervisor / Runtime Host | Системный менеджер процессов, C Workers и runtime-процессов; не является серверным Niagara Supervisor и не исполняет FBD-граф сам по себе |
| FBD Runtime | Детерминированное вычисление FBD-графа в рамках Station Runtime |
| Point Runtime | Единая модель значений, timestamp, quality, provenance и прав владения точками |
| Publish/Deployment Manager | Проверка, доставка, подготовка, активация, подтверждение и откат версии Station |
| Station Protocol | Защищённый обмен между станциями: значения, quality, alarms/events, diagnostics, команды и deployment control |

Продуктовая роль AVIC SCADA / Niagara Supervisor не должна смешиваться с системным Rust Supervisor. Первый — полноценная серверная станция и диспетчерский уровень; второй — внутренний менеджер жизненного цикла процессов.

## 3. Единая модель FBD и исполнения

FBD Studio — authoring-модель. Она не должна непосредственно исполняться браузером или передаваться как изображение.

Целевая цепочка:
1. Workbench сохраняет исходный граф и его ревизию.
2. Валидатор проверяет структуру, типы, порты, связи, циклы, зависимости, точки и параметры.
3. Компилятор преобразует поддерживаемый граф в версионированный канонический AVIC Execution IR — формат/байткод, независимый от CPU и ОС.
4. Проверяется совместимость IR с capabilities целевого Station Runtime.
5. Формируется подписанный deployment package с manifest, версиями контрактов, точками, bindings, политиками и контрольными суммами.
6. Целевой Station Runtime загружает пакет в неактивную область, проверяет подпись, целостность, совместимость и ресурсы.
7. Только после успешной проверки выполняется контролируемая активация с подтверждением состояния и возможностью rollback.

Целевое решение: один Rust FBD execution engine и один набор семантических контрактов блоков для серверного и embedded Runtime. Сначала используется интерпретатор канонического IR; оптимизированная компиляция допустима позже, если сохраняет ту же семантику.

### Жёсткая граница владения — без двух runtime

**Rust является единственным производственным владельцем исполнения и координации автоматизации.** Это шире, чем просто вычисление отдельных FBD-блоков. Rust Station Runtime обязан владеть:
- расписанием и запуском всех execution tasks/cycles;
- порядком вычисления графов и координацией зависимостей между FBD-стратегиями внутри Station;
- межграфовым обменом значениями, событиями и состоянием через единый Point/Signal Runtime;
- согласованными снимками входов и атомарной фиксацией результатов цикла;
- распространением quality, timestamp и provenance;
- жизненным циклом stateful-блоков и сохранением/восстановлением их состояния;
- арбитражем владельца управляющих выходов, проверкой lease/fencing и исполнением разрешённых команд через выделенный command path;
- deadline/overrun/watchdog diagnostics и безопасным поведением при деградации;
- локальным восстановлением после рестарта и потери связи.

Python Core остаётся инженерным и административным control plane:
- UI/API, проекты, редактирование и хранение исходного FBD-графа;
- конфигурация Station и подготовка deployment package;
- пользователи, RBAC, лицензирование, approvals и audit;
- инженерная диагностика, отчёты, архивы и диспетчерские сервисы;
- отправка подписанного deployment задания и получение статуса от Runtime.

Python **не** планирует production execution cycles, не исполняет production FBD, не маршрутизирует runtime-сигналы между FBD-графами, не владеет состоянием runtime-блоков и не пишет напрямую в физические выходы в обход Rust Runtime. Он не должен быть посредником в критическом цикле.

### Запрет параллельной реализации

Не создаём постоянные Python и Rust реализации одного production runtime. Не вводим промежуточный «гибридный» режим, где часть блоков или стратегий исполняется Python, а часть Rust, и не делим одну цепочку FBD между двумя движками.

Переход выполняется по принципу **replace-before-enable**:
1. Зафиксировать семантику текущего Python исполнения тестовыми векторами и эталонными сценариями.
2. Реализовать в Rust полный контракт нужного набора блоков, межграфовую координацию и Point Runtime.
3. Сравнить Rust с Python только в offline CI/test harness; Python не обслуживает production runtime параллельно.
4. Перевести выбранную Station целиком на Rust после прохождения функциональных, fault, timing и safety gates.
5. Отключить production Python FBDExecutionService для этой Station; после полной миграции удалить его production path. Не оставлять автоматический fallback на Python при отказе Rust.

Если Rust Runtime недоступен или не совместим с пакетом, deployment должен быть отклонён/остановлен с явным статусом. Нельзя незаметно переключать исполнение на Python.

Python simulator допустим только как временный offline test oracle и инструмент инженерной симуляции до миграции. Он не является альтернативным production runtime и не участвует в управлении реальным оборудованием. После стабилизации Rust semantic engine его роль должна быть сокращена до тестовых fixtures либо удалена.

Эта граница обязательна для всех следующих DEV-этапов и должна проверяться по dependency graph, ownership matrix и тестам отсутствия двойного исполнения.

## 4. Где исполняется Station

### Server Station (AVIC SCADA)
- Может выполнять FBD и программные стратегии на сервере.
- Может исполнять supervisory/coordination logic, расписания и интеграционные сценарии.
- Предоставляет операторскую графику, архивы, alarms, отчёты и инженерные операции.
- При потере связи с удалённым контроллером не должна считать локальное вычисление доказательством исправности физического оборудования.
- Не должна быть единственным местом критичной локальной автоматики, если она обязана продолжаться при потере сервера/сети.

### Controller Station (AVIC Controller)
- Выполняет локальную автоматику, PID, таймеры, блокировки и локальные последовательности.
- Управляет локальными I/O и поддерживаемыми драйверами.
- Продолжает автономное выполнение при потере SCADA/сети.
- Имеет локальную политику startup, watchdog, power recovery, quality fallback и safe state.
- Получает от сервера конфигурацию и deployment package, а не требует непрерывного удалённого вычисления каждого FBD-блока.

### External Controller
Поддержка стороннего контроллера не означает, что AVIC может загружать собственный IR на произвольное устройство. Допускаются два явных режима:
- интеграция как field device через поддерживаемый протокол, без принудительной перепрошивки/перепрограммирования;
- загрузка стратегии только через документированный vendor SDK/API или специально поддерживаемый AVIC adapter/target compiler.

Если способ загрузки программы отсутствует, AVIC показывает External Controller как интегрированное устройство, а не обещает deployment FBD на него.

## 5. Модель точек и единоличное владение

Каждая точка имеет стабильный AVIC ID и разделённые атрибуты:
- Point Definition — тип, единица, направление, инженерное описание;
- Point Binding — физический или программный источник;
- Execution Owner — единственный узел, которому разрешено вычислять/публиковать управляющий результат;
- Command Authority — узел/роль, которому разрешено отправить физическую команду;
- Presentation Binding — привязка к графике;
- Quality / timestamp / provenance — достоверность и происхождение значения.

Физический вход может считываться на контроллере, обрабатываться его Station и отображаться на сервере. Графика — потребитель точки, а не место исполнения FBD.

Для каждого физического управляющего выхода должен существовать один активный владелец. Server Station и Controller Station не могут одновременно независимо писать в один выход. Передача владельца требует fencing/lease, согласованного перехода, подтверждения фактического состояния и безопасного поведения при потере связи.

Команда на поле проходит отдельный Command Manager с RBAC, interlocks, качеством, пределами, подтверждением/feedback и audit. Публикация FBD virtual point не является полевой записью.

## 6. Циклы и детерминизм

FBD Runtime должен поддерживать:
- явные execution tasks/cycles и периоды, а не произвольный поток на каждый FBD документ;
- приоритеты, deadlines, budget/overrun diagnostics;
- детерминированный порядок вычисления графа;
- типизированные значения и единые правила округления/ошибок;
- определённую семантику stateful blocks (PID, timers, latches, hysteresis, edge detectors);
- атомарную фиксацию состояния одного цикла: ошибка не должна частично фиксировать состояние графа;
- явные правила инициализации/сохранения состояния при restart/deploy;
- quality propagation и fail-safe поведение;
- отсутствие сетевых вызовов в синхронном пути вычисления блоков.

Периоды цикла выбираются по возможностям платформы и приёмочным требованиям. Текущий Python минимум 100 ms не является обещанием real-time или гарантией детерминизма.

## 7. Межстанционное взаимодействие

Станции обмениваются только необходимыми данными и командами через отдельный защищённый Station Protocol. Он не должен смешиваться с C Worker IPC, Rust Host Control IPC или полевыми BACnet/Modbus/MQTT протоколами.

Протокол должен иметь версионированные контракты, identity/authentication, bounded messages/queues, deadlines, replay protection, sequence/revision, quality/timestamp, reconnect и reconciliation. Локальная логика не должна зависеть от постоянной доступности Station Protocol.

## 8. Сопоставление с текущей реализацией

| Текущий компонент | Фактическое состояние в проверенной базе main | Целевое изменение |
|---|---|---|
| Station domain model | В основном project_id и config_revision | Расширить Station manifest, runtime profile, capabilities, deployment revision и ownership metadata |
| FBD Studio | Python persistence, authoring graph | Сохранить как authoring source; не использовать как runtime artifact |
| FBD Studio compiler | Частичный перевод в Core FBD; поддерживается подмножество блоков | Канонический IR, полный версионированный block contract и capability validation |
| FBDService / simulate | Python evaluation | Только offline engineering simulation/test oracle на переходном этапе; не production execution |
| FBDExecutionService | Python threads; отдельный worker на стратегию; период 100–60000 ms; publishes virtual FBD points | Полностью заменить единым Rust Station Runtime; после миграции отключить и удалить production path |
| PointRuntimeService | Python, физические и виртуальные точки; входные публикации драйверов и FBD output отдельно | Python сохраняет engineering/persistence API; production snapshots, signal routing, quality и output ownership принадлежат Rust Runtime |
| Physical command path | Контракт DEV85 говорит, что Command Manager / field write ещё не подключены | Отдельный безопасный Command Manager и feedback path |
| Graphics bindings | Ссылаются на стабильные point IDs | Сохранить; графика читает распределённые point snapshots/subscriptions |
| DeploymentManager | Экспорт/проверка пакета и staging; активация не завершена | Station deployment protocol, signatures, target compatibility, staged activation/rollback |
| Rust Supervisor | Отдельный process/worker lifecycle foundation; текущая цепочка PR строит host control transport | Supervisor управляет процессами Runtime/Workers, но не исполняет FBD |

## 9. Результаты аудита и найденные риски

### Подтверждено кодом/документами
- В DEV102 FBD явно был simulation-only: runtime_published=false, field_writes_performed=false.
- DEV103 добавил cyclic Python FBD execution и read-only virtual FBD points. Это не физические команды.
- DEV95 компилятор поддерживал только ограниченный набор блоков; неподдерживаемые блоки отклонялись, а публикация и field writes оставались выключенными.
- DEV97 описывает stateful HYSTERESIS в Python runtime state, сбрасываемом на новом start generation.
- Point Runtime DEV85 описывает publish как входное измерение и явно отделяет будущую запись команды через Command Manager.
- Station domain model в просмотренном исходнике минимальна и ещё не содержит полноценного host/deployment/runtime profile.
- DeploymentManager умеет безопасно формировать/проверять переносимый пакет и staged import; package authenticity/signing и полноценная activation — отдельные незавершённые capabilities.
- В просмотренных путях main Rust FBD interpreter/runtime не обнаружен. Rust Supervisor и FBD Runtime — разные подсистемы.

### Риски, требующие закрытия
1. Два разных runtime семантических контракта Python и Rust могут давать разные результаты.
2. Per-document Python daemon threads не дают требуемой централизованной task scheduling/priority/budget модели.
3. Нельзя объявлять текущие virtual FBD points реальными physical outputs.
4. Не определены канонический IR, runtime ABI и compatibility matrix.
5. Не завершены безопасные command/write/feedback и ownership transfer.
6. Нельзя мигрировать FBD на контроллер до реализации restart-safe stateful blocks и atomic publish/rollback.
7. Нельзя допустить параллельное управление одним физическим выходом с SCADA и контроллера.

## 10. Последовательность реализации

1. DEV342 — Architecture contract: Station model, Runtime roles, Execution IR, point ownership, deployment lifecycle и compatibility gates.
2. DEV343 — Station manifest & capabilities: схема Station package, host profile, component catalog, runtime version, task definitions, point bindings, ownership metadata.
3. DEV344 — FBD semantic contract: единые typed ports, block semantics, stateful block lifecycle, quality propagation, deterministic test vectors.
4. DEV345 — Canonical FBD IR: версионированный CPU-independent IR, validator, compiler output, compatibility tests.
5. DEV346 — Rust FBD Runtime prototype: deterministic interpreter и task scheduler с differential tests против Python reference.
6. DEV347 — Server Station Runtime: запуск того же Rust FBD Runtime на сервере AVIC SCADA, Python Core остаётся control plane.
7. DEV348 — Publish/Deployment: staged upload, signature, prepare/activate/acknowledge/rollback и восстановление после потери питания/сети.
8. DEV349 — Controller Station profile: облегчённый runtime, локальные драйверы/I/O, startup recovery, автономная работа и resource budgets.
9. DEV350 — Station Protocol: безопасный межстанционный обмен, subscriptions, quality, alarms, commands, reconnect/reconcile.
10. DEV351+ — Ownership transfer и реальные полевые испытания: сначала лабораторные стенды, затем реальные AHU/насосные сценарии; никаких production write до прохождения acceptance.

Каждый этап должен иметь русскую документацию, журнал сборки, unit/integration/fault tests, Windows и Linux CI, измерения циклов и memory budget. Переход к следующему этапу не отменяет незакрытые safety gates.

## 11. Критерии принятия

Архитектура не считается реализованной, пока не доказаны:
- единая production реализация Rust Station Runtime на server и embedded targets; Python не участвует в production execution;
- воспроизводимые результаты на одинаковых входных данных;
- отсутствие недопустимых jitter/overrun на выбранных циклах и целевом железе;
- автономная работа Controller Station при потере сервера и сети;
- restart/recovery без двойного владельца физического выхода;
- атомарная публикация и откат;
- корректное quality propagation;
- запрет несанкционированных/устаревших команд;
- проверенная Windows/Linux совместимость и ресурсные пределы.

До прохождения этих критериев статус — architecture/design/prototype, а не production-ready.


## 12. Архитектурные ориентиры и окончательная продуктовая позиция

### 12.1. Основной ориентир — Niagara

AVIC использует Niagara Station как основной архитектурный ориентир на уровне продуктовой модели:
- Station — переносимая единица приложения и исполнения, содержащая компоненты, сервисы, точки, связи, расписания, тревоги, истории, графические представления и политики;
- Workbench — единая инженерная среда для обнаружения, конфигурирования, разработки, проверки и публикации;
- модульность и расширяемость через версионированные компоненты, драйверы и capability contracts;
- одинаковая инженерная модель для серверной и контроллерной Station;
- распределённая система из нескольких автономных Station, а не один центральный процесс, от которого зависит вся автоматика.

Это архитектурное заимствование принципов, а не копирование Niagara API, форматов, кода или ограничений платформы. AVIC сохраняет собственные контракты, IR, runtime ABI, security model и deployment format.

### 12.2. Siemens — промышленный ориентир качества и жизненного цикла

Из практик Siemens учитываются:
- предсказуемое циклическое исполнение, приоритеты, watchdog, диагностика времени цикла и перегрузки;
- безопасные состояния, interlocks, контроль качества входов и подтверждение фактического состояния выходов;
- staged engineering changes, проверка совместимости, контролируемая активация и rollback;
- диагностика аппаратуры, связи, модулей I/O и причин отказа;
- разграничение доступа, аудит и защищённое обновление;
- резервирование и восстановление там, где это оправдано профилем системы.

AVIC не копирует закрытую привязку к конкретному семейству PLC или инженерному инструменту. Цель — сохранить гибкость Niagara-подобной Station и добавить промышленную дисциплину Siemens. Ни одно safety-critical назначение не считается сертифицированным только на основании архитектурного сходства; соответствие стандартам и сертификация требуют отдельного процесса.

### 12.3. Продуктовая модель исполнения

Поддерживаются три явных профиля:
1. **Server Station** — полноценная Station на Windows/Linux сервере или промышленном компьютере; может исполнять автоматику и одновременно предоставлять supervisory-функции.
2. **Controller Station** — облегчённая автономная Station на собственном AVIC Controller/embedded target; выполняет локальные циклы, I/O и драйверы при отсутствии сервера.
3. **External Device/Controller** — стороннее оборудование, интегрируемое по штатному протоколу. Загрузка AVIC-программы возможна только при наличии документированного vendor SDK/API или проверенного target adapter.

Одна инженерная модель и один канонический IR не означают, что любой Station package запускается на любом Host. Manifest/capabilities и deployment validator обязаны проверить CPU/OS/architecture, Runtime ABI, block set, driver availability, memory/CPU budgets, I/O mapping, security policy и timing budget. Неподдерживаемый пакет не активируется.

### 12.4. Единоличное владение и границы подсистем

| Функция | Целевой единственный владелец |
|---|---|
| Проекты, FBD authoring, инженерная конфигурация, RBAC, licensing, audit | Python AVIC Core / Workbench |
| C Worker process lifecycle, process tree, heartbeat, restart/quarantine | Rust Supervisor / Runtime Host |
| Протокольный обмен с полевым устройством | соответствующий C Worker или явно поддерживаемый native Rust driver |
| Нормализованные production point values, quality, timestamps, provenance, snapshots | Rust Station Point/Signal Runtime |
| FBD execution, inter-graph scheduling, stateful block state | Rust Station Runtime |
| Разрешение и отправка физической команды, fencing и ownership | Rust Station Runtime + Command Manager |
| Графика, инженерные запросы, отчёты и операторское представление | AVIC SCADA services/UI; только чтение/подписка на authoritative runtime state |
| Межстанционный обмен | отдельный Station Protocol |

Rust Supervisor и Rust Station Runtime — разные логические подсистемы и владельцы разных жизненных циклов. Supervisor управляет процессами и C Workers; Station Runtime исполняет Station и владеет автоматизацией. Они могут размещаться на одном Host, но их API, state ownership и failure domains должны оставаться разделёнными.

### 12.5. Уточнение по DEV340 и миграции Point Runtime

Формулировка DEV340-A, где Python AVIC Core указан владельцем point values/quality/Point Runtime, отражает ранее рассмотренную промежуточную границу и **считается superseded для целевой архитектуры** этим ADR. Она не должна использоваться как конечный контракт.

При этом DEV342 не разрешает преждевременно удалить существующий Python PointRuntimeService или Python adapter publication path. До готовности Rust Station Point/Signal Runtime они могут оставаться частью текущей реализации, но:
- это временная legacy implementation, а не целевой owner;
- запрещено включать параллельную публикацию одного production point из Python и Rust;
- переход выполняется поэтапно с явным source-of-truth/ownership fencing на каждый point binding;
- сначала определяется и тестируется ingress contract от драйверов/Workers к Station Runtime;
- затем Rust принимает authoritative value/quality/snapshot ownership для выбранного профиля целиком;
- Python после переключения получает read model/events для API, графики и архивирования, но не становится вторым владельцем runtime state;
- нельзя объявлять migration complete, пока все активные production bindings и quality transitions не принадлежат единому runtime owner.

Существующие Python-only protocol adapters (если они остаются) могут быть временным acquisition bridge только при явном ingress contract и без принятия решений о FBD execution, runtime point authority или field command ownership. Для контроллерного профиля должны быть доступны поддерживаемые native Rust/C Worker drivers; зависимость Controller Station от Python процесса запрещена.

### 12.6. Решение о последовательности разработки

Порядок определяется зависимостями, а не названием подсистем:
1. Зафиксировать ownership matrix, Station Manifest/capabilities, runtime ABI и протоколы между подсистемами.
2. Довести Rust Supervisor/Host Control до безопасного управления C Worker процессами; мигрировать драйверы по одному протоколу с parity и fault acceptance. Не переносить все драйверы одновременно.
3. Параллельно формализовать driver ingress и Point/Signal Runtime contract, чтобы не закрепить Python как конечного владельца данных.
4. Реализовать FBD semantic contract и канонический IR.
5. Реализовать Rust Station Runtime, включая Point/Signal Runtime и единый command ownership path.
6. Перевести Server Station целиком на Rust production runtime; отключить Python production execution только после acceptance.
7. Реализовать Controller Station profile на том же execution engine, затем Station Protocol, deployment recovery и полевые испытания.
8. Удалять legacy Python process/runtime paths только после доказанной функциональной, fault, security и compatibility parity.

Ни один этап не должен создавать второй production owner. Offline Python oracle допустим только в тестах/инженерной симуляции и не подключается к полевому command path.
