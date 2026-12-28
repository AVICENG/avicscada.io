# Niagara ZIP / JACE — обязательная поведенческая спецификация AVIC

Статус: нормативная архитектурная спецификация для BACnet-ветки и Station Runtime.
Источник поведения: предоставленный пользователем `niagara.zip`, включая BACnet runtime/workbench classes и их XML/JAR metadata. Это спецификация поведения, не требование копировать Java-реализацию.

## 1. Неизменяемые правила

1. Одна BACnet Network на уровне Station; IP и MS/TP — link-layer ports этой Network, а не самостоятельные драйверы и не отдельные Device/Point managers.
2. Один BACnet C Worker обслуживает все link ports одной Network. Rust Supervisor владеет процессом, поколением, inherited serial handles, leases, restart/reap и fencing.
3. Rust Station Runtime владеет канонической Station-моделью, компонентами, ссылками, точками, расписаниями, тревогами, историей, командами, разрешениями, audit и локальным хранилищем. C Worker не владеет Station disk/WAL/history и не подменяет Station.
4. PC и JACE-class controller исполняют один Station Artifact contract. Workbench — инженерный инструмент, не обязательная часть контроллерного runtime.
5. JACE/Edge Station должна исполнять загруженную конфигурацию локально и продолжать управление при потере Engineering/Central connection. Связь с Central не является циклом исполнения PID/FBD или условием опроса BACnet.
6. Python отсутствует в production, runtime, тестах, сборке и CI. В BACnet-ветке нет Modbus или иных протоколов.
7. Нельзя объявлять multi-port, routing, JACE parity или Niagara parity готовыми на основании DTO, реестра, CMake-флага или успешной компиляции отдельно взятого модуля.

## 2. Niagara BACnet class map

| Niagara class | Обязательное поведение | AVIC ownership / целевой компонент |
|---|---|---|
| `javax.baja.bacnet.BBacnetNetwork` | Одна общая BACnet Network service; общие managers/workers и общая точка входа для портов | Rust Station BACnet Network model + один supervised C Worker |
| `com.tridium.bacnet.stack.network.BBacnetNetworkLayer` | Общий Network Layer для нескольких портов; маршрутизация NPDU; сохранение ingress/source port | C shared BACnet Network Layer, без глобального выбора одного datalink |
| `com.tridium.bacnet.stack.network.BNetworkPort` | Каждый порт имеет network number, link, status/fault, enabled, port identity, poll service и собственный lifecycle | C port runtime context, конфигурация/статус отражаются в Rust Tree |
| `com.tridium.bacnet.stack.network.BBacnetRouterTable` | Network number → port ID; уникальность network number; маршрутизация удалённых сетей | C router table с проверками и тестами маршрутов |
| `com.tridium.bacnet.stack.link.BBacnetLinkLayer` | Общий контракт link layer | C link-layer interface |
| `com.tridium.bacnet.stack.link.ip.BBacnetIpLinkLayer` | BACnet/IP link endpoint и независимый receive/send lifecycle | C BACnet/IP port adapter |
| `com.tridium.bacnet.stack.link.mstp.BBacnetMstpLinkLayer` | MS/TP link endpoint, serial settings, token/FSM timing и независимый lifecycle | C MS/TP port adapter; serial handle передаёт только Supervisor |
| `com.tridium.bacnet.stack.BBacnetPoll` | Обычный polling service для не-MS/TP порта | Отдельный poll service на port context |
| `com.tridium.bacnet.stack.BBacnetMultiPoll` | MS/TP-specific polling service | Отдельный multi-poll service на MS/TP port context |
| `BBacnetDeviceManager` / `BacnetDeviceLearn` | Общий Device Manager; global/targeted Who-Is, I-Am; Learn не привязан к отдельной странице транспорта | Rust Station manager/API + общий C BACnet service |
| `BBacnetPointManager` / `PointLearn` | Общий Point Manager; Object_List, RPM только при capability/segmentation support, иначе RP; cancellation/progress и Niagara Learn fields | Rust point model/manager + C BACnet reads |

## 3. Жизненный цикл BACnet Network

- Network создаёт и владеет множеством port contexts.
- Port ID и BACnet network number уникальны в пределах Network. Port identity сохраняется во всех событиях, ответах, discovery observations и маршрутах.
- Каждый port независимо проходит configured → starting → online/fault → stopping. Ошибка одного порта не должна останавливать исправные порты.
- Shared Network Layer принимает NPDU от конкретного ingress port и сохраняет этот port как source context для ответа/маршрута.
- Router table связывает DNET с выходным port ID. Реализация обязана обрабатывать DNET/SNET, SADR/DADR и hop count согласно BACnet routing semantics; запрещено отправлять пакет обратно на ingress port без требуемой маршрутизации.
- Выбор poll service выполняет `BNetworkPort.started()`: MS/TP link всегда получает `BBacnetMultiPoll`; для остальных link `multiPoll=true` также выбирает `BBacnetMultiPoll`, а `multiPoll=false` — `BBacnetPoll`. В архиве свойство `multiPoll` и начальный `pollService` по умолчанию включены в MultiPoll. Поэтому правило «IP всегда BBacnetPoll» неверно. Один общий poll loop, который теряет port identity и настройки каждого port service, не является эквивалентом Niagara.
- MS/TP port использует serial settings Niagara-профиля: baud rate, station address, max master, max info frames, extended frames support и usage timeout. Inherited handle принадлежит Supervisor; Worker не открывает serial path самостоятельно.
- Network discovery и Point Learn работают через общую BACnet Network и учитывают network/port selection. Не создавать транспортно-специфичные дубликаты Device Manager или Point Manager.

## 4. JACE-class Station Runtime

JACE — это размещение Station, а не отдельная BACnet gateway архитектура.

На контроллер загружается тот же versioned Station Artifact, содержащий проверенную инженерную конфигурацию, компоненты, ссылки, параметры, FBD/logic IR, bindings, зависимости и page bundle, который может исполняться на PC. Контроллеру не требуется полный Engineering Workbench.

На JACE локально исполняются:
- Rust Station Runtime и FBD scheduler;
- Point/Signal Runtime и BACnet Network service;
- local command authorization, interlocks, audit и generation fencing;
- alarms/events, schedules, history и локальное персистентное хранилище;
- опубликованный Station Presentation Runtime для разрешённых операторских страниц.

Central/Engineering используется для authoring, validation, versioning и deployment. Потеря связи с Central не должна останавливать локальные циклы, BACnet polling/COV, расписания, тревоги или локально разрешённые команды. Синхронизация с Central — доставка/репликация данных и управление deployment, а не перенос реального времени управления на сервер.

Deployment должен иметь транзакционные стадии Prepare → Validate → Stage → Activate → Confirm либо Rollback; все операции привязаны к Artifact ID и Generation. Старое поколение fenced после активации нового. Секреты и права не передаются в открытом виде Worker-командам.

## 5. Проверки соответствия — обязательные gates

| Gate | Минимальное доказательство |
|---|---|
| Single Network / many ports | Интеграционный тест с несколькими IP/MS/TP port contexts внутри одного Worker |
| Independent lifecycle | Отключение/ошибка одного порта не останавливает другой; повторный запуск только отказавшего порта |
| Source port preservation | Ответ на запрос через тот же корректный port context; тесты ingress/egress |
| Router table | DNET/SNET, SADR/DADR, hop count, unknown network, duplicate network number, loop prevention |
| Poll services | Отдельный обычный poll для IP и multi-poll для MS/TP; тайминги и fairness |
| MS/TP | Реальный inherited serial handle, token/FSM, baud/address/max-master/max-info-frames/usage-timeout tests |
| Device Manager / Learn | Global и targeted discovery; конфликтующие device instance не сливаются; network/port selection сохраняется |
| Point Manager / Learn | Object_List; RPM capability/segmentation gate; fallback на RP; progress/cancel; поля Learn |
| JACE autonomy | Интеграционный тест: отключить Central после activation и подтвердить локальные scheduler, points, alarms, schedules, history и BACnet |
| Artifact parity | Один и тот же Station Artifact валидируется и исполняется на PC и JACE target profile |
| No Python / no other protocols | CI scan всех production/test/build/CI деревьев; BACnet branch содержит только BACnet изменения |

## 6. Текущее подтверждённое ограничение

На момент добавления этой спецификации C Worker всё ещё использует `dlenv_init()` для BACnet/IP; конфигурация принимает один IP endpoint с обязательным положительным `network_number`. CMake включает `BACDL_MULTIPLE=1`, но сам флаг не реализует общий Niagara Network Layer. Реестр `bacnet_network_ports` хранит записи, но не запускает полноценные link contexts, poll services и NPDU router. Поэтому multi-port BACnet и JACE parity остаются **не реализованными** до прохождения gates раздела 5.

IPC поле `registered_port_count` означает только число записей в конфигурационном реестре. Оно не означает число запущенных/работающих Niagara Network ports.

## 7. Правило изменений

Перед изменением реализации указывать Niagara class/behavior из раздела 2, затем менять единственный канонический Rust/C путь и добавлять поведенческий тест соответствующего gate. Если код не воспроизводит указанное поведение — исправлять код или явно оставлять gate незакрытым. Не создавать альтернативную архитектуру, второй Worker, второй manager, второй Station Runtime или временную Python реализацию.

## 8. Повторная сверка байткода niagara.zip (2026-12-24)

Проверены непосредственно классы из bacnet-rt.jar (javap -p и javap -p -c), а не только названия модулей:

- BBacnetNetworkLayer.getPortByNetwork() ищет среди всех дочерних BNetworkPort и при двух одинаковых network number пишет ошибку конфигурации и возвращает null.
- BNetworkPort.started() назначает port ID; выбирает BBacnetMultiPoll, если link — BBacnetMstpLinkLayer или multiPoll=true, иначе BBacnetPoll; затем вызывает linkInit().
- BNetworkPort.doEnable() выполняет linkInit → addLinkListener → linkStart → updateRouterAddress → pollStart, отправляет I-Am-Router-To-Networks, NetworkNumberIs и локальный I-Am, после чего переводит порт в enabled/OK.
- BNetworkPort.rcvIndication() разбирает NPDU с network number данного порта, записывает сам BNetworkPort как sourcePort и помещает NPDU в очередь общего BBacnetNetworkLayer.
- BNetworkPort.stackStopped() останавливает poll service, удаляет router entries по port ID, снимает listener, вызывает linkStop() и linkCleanup().
- BBacnetNetworkLayer.receiveRemoteTraffic() сначала отправляет DNET на непосредственно подключённый network без уменьшения hop count. Для маршрута через router и global broadcast hop count уменьшается; если после уменьшения он равен нулю, дальнейшая пересылка прекращается. Global broadcast сначала попадает в локальный transport, затем пересылается на остальные порты, кроме ingress.
- Initialize-Routing-Table содержит список BBacnetRouterEntry: DNET(2), portId(1), portInfoLength(1), portInfo(n). portId=0 удаляет запись по DNET; ненулевой portId добавляет/обновляет маршрут. Пустая таблица запрашивает таблицу маршрутизатора; ответ Initialize-Routing-Table-Ack несёт таблицу. Полученный ACK Niagara только обрабатывает/логирует, не использует его для обучения маршрутов.
- BBacnetIpLinkLayer.udpPort имеет default 0xBAC0 (47808); присутствуют adapter, IP address, IP device type, BBMD address, registration lifetime, BDT и FDT.
- BBacnetMstpLinkLayer содержит portName, mstpTrunk, baudRate, mstpAddress, maxMaster, maxInfoFrames, supportExtendedFrames, usageTimeout. Байткод показывает defaults: COM1, trunk 0, 9600 baud, station address 0, maxMaster 127, maxInfoFrames 20, extended frames false, usage timeout 20 ms. Это defaults Niagara, а не значения, которые следует безусловно навязывать всем устройствам.


### Физическая топология целевого AVIC устройства: 2 × RJ45 + 2 × RS-485

Повторная проверка `niagara.zip` непосредственно по `bacnet-rt.jar` подтвердила:

- **Два RJ45:** создаются два отдельных `BBacnetIpLinkLayer` внутри двух `BNetworkPort`. У каждого IP link собственные `adapter`, `adapterId`, `ipAddress` и `udpPort`. Байткод перечисляет системные `NetworkInterface`, выбирает интерфейс по `adapterId`, конкретный IPv4 по `ipAddress` и открывает UDP socket, привязанный к этому локальному адресу. Это именно выбор двух физических Ethernet-интерфейсов, а не два UDP endpoint на одном интерфейсе. Если оба RJ45 используются как два routed BACnet link, они должны представлять разные IP/L2 сегменты; подключение обоих к одной broadcast domain как двух разных DNET может создать петли/дублирование.
- **Два RS-485:** создаются два отдельных `BBacnetMstpLinkLayer` внутри двух `BNetworkPort`. У каждого свой `portName` (serial service/OS port), свой `mstpTrunk` и собственные baud/MAC/max-master/max-info-frames/usage-timeout параметры. `portName` по умолчанию равен `COM1`, поэтому для двух физических линий обязательно задаются два разных serial endpoint; `mstpTrunk` выделяется независимо из trunk pool. `linkCommStart()` запускает platform driver для соответствующего serial port. Лицензия Niagara задаёт `port.limit`; байткод ограничивает его максимумом 6 и использует этот лимит для выделения независимых trunk. Для двух линий лицензия должна разрешать минимум два MSTP port.
- **Все четыре link входят в один `BBacnetNetworkLayer`.** `getPorts()` собирает все дочерние `BNetworkPort`; маршрутизация выбирает порт по DNET/network number, а `BNetworkPort.rcvIndication()` сохраняет точный ingress port. Каждый из четырёх портов должен иметь собственный уникальный положительный BACnet network number; `0` переводит порт в fault, дубликат отклоняется.
- `BBacnetNetworkLayer.ipPort` — отдельная ссылка на один предпочтительный IP port для fallback polling, когда pollable не содержит DNET. Это не отменяет остальные IP ports и не превращает их в отдельные BACnet Networks. Для двух RJ45 нужно назначить один primary/fallback IP port, второй остаётся полноценным портом общего Network Layer.
- Каждый `BNetworkPort` имеет собственный `pollService`. `multiPoll` по умолчанию true, поэтому IP port тоже использует `BBacnetMultiPoll` по умолчанию; MS/TP всегда требует `BBacnetMultiPoll`. Если `multiPoll=false` на обычном IP port, Niagara использует `BBacnetPoll`.

Целевая AVIC-конфигурация, следовательно, ровно четыре link context: `ip/eth0`, `ip/eth1`, `mstp/rs485-0`, `mstp/rs485-1`; одна BACnet Network, одна router table, один Device Manager, один Point Manager и один C BACnet Worker. Две RS-485 линии физически независимы: каждая принадлежит только BACnet MS/TP и не разделяет шину с Modbus RTU.

### Текущие несовпадения AVIC, которые остаются открытыми

1. C Worker фактически запускает только один dlenv_init() BACnet/IP link. dispatch_bacnet_network_npdu() передаёт настроенный положительный network number единственного IP link. Реальные дополнительные IP и MS/TP link contexts не создаются и не опрашиваются.
2. bacnet_network_link.c содержит MS/TP send adapter, но это не полноценный MS/TP receive/token/poll lifecycle в общем Network Layer.
3. Rust Host Control по-прежнему трактует bacnet-ip и bacnet-mstp как разные DriverProtocol/Worker identities. merge_signed_mstp_ports_config() готовит несколько serial endpoints для отдельного BACnet-MSTP Worker; это не доказывает один общий BACnet Network с IP и несколькими MS/TP ports.
4. Конфигурация ports[] пока не несёт канонический BACnet network number и стабильный port identity в том контракте, который реально потребляет C Worker.
5. Нет полного Niagara-equivalent Initialize-Routing-Table/ACK, router status/lifetime и независимого per-port enable/disable lifecycle на реально запущенных IP/MS/TP link contexts. Исправления wire parsing и hop count — только часть соответствия, не закрытие маршрутизатора целиком.


- Повторная проверка `BNetworkPort.changed()` подтвердила: `networkNumber == 0` переводит порт в fault (`Invalid network number`); при `networkNumber > 0` проверяется уникальность и обновляется router table. AVIC больше не должен регистрировать `ip/default` с номером 0.
- В AVIC ранее ошибочно появились тесты на 45 физических портов: это не целевая аппаратная конфигурация и не требование Niagara. Их заменяем проверкой четырёх реальных физических link: два RJ45 BACnet/IP и две независимые RS-485 BACnet MS/TP. Внутренний предел реестра 255 — только техническая ёмкость массива, не число портов устройства и не Niagara hardware limit.
- C Worker configure теперь требует положительный `network_number` (1..65534) и передаёт его в ingress dispatch и shared Network Layer. Для полноценной интеграции Station Tree/Artifact ещё требуется канонически доставлять этот номер из Station-модели, а не задавать его отдельной локальной настройкой.

Следовательно, текущий runtime не имеет Niagara multi-port parity. Fail-closed ограничение на один BACnet/IP port сохраняется до появления одного общего Worker/Network, реального receive/send/poll на каждом порту, port identity в каждом NPDU и межпортовых integration tests.

## 9. Физические интерфейсы и логические BACnet-порты — разные уровни

- Четыре разъёма целевой платы AVIC (2 × RJ45 + 2 × RS-485) — инвентаризация конкретной аппаратной комплектации, а не лимит Niagara, Station или BACnet Network.
- Один Ethernet-интерфейс может одновременно нести несколько IP-протоколов. BACnet/IP binding не резервирует RJ45 целиком и не запрещает другие драйверы Station.
- Каждый физический RS-485 bus получает один эксклюзивный protocol binding/lease. Два разных протокола на одной линии не допускаются; разные RS-485 линии могут иметь разные драйверы.
- BACnet Network Layer содержит только BACnet-порты. Modbus RTU, Modbus TCP, OPC UA и другие драйверы не помещаются в BACnet port registry и не добавляются в BACnet C Worker.
- Текущая ёмкость BACnet port registry — 255 записей (8-bit port ID); это техническая ёмкость структуры, не доказательство, что все 255 портов одновременно реализованы и запущены. Для inherited serial handles действует тот же диапазон индексов, но реальная доступность ограничивается физическими интерфейсами, Supervisor leases и runtime lifecycle.
- Текущий C Worker по-прежнему запускает только один реальный BACnet/IP link. Наличие MS/TP adapter, network link API или тестов на 45 логических записей не означает, что MS/TP и multi-port lifecycle уже включены в рабочий путь. До подключения всех port contexts, per-port polling и обратной маршрутизации через исходный ingress port multi-port Niagara parity не заявляется.

