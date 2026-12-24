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
- IP использует обычный `BBacnetPoll`; MS/TP использует `BBacnetMultiPoll`. Один общий глобальный poll loop, который теряет port identity, не является эквивалентом Niagara.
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

На момент добавления этой спецификации C Worker всё ещё использует `dlenv_init()` для BACnet/IP; конфигурация принимает один IP endpoint. CMake включает `BACDL_MULTIPLE=1`, но сам флаг не реализует общий Niagara Network Layer. Реестр `bacnet_network_ports` хранит записи, но не запускает полноценные link contexts, poll services и NPDU router. Поэтому multi-port BACnet и JACE parity остаются **не реализованными** до прохождения gates раздела 5.

IPC поле `registered_port_count` означает только число записей в конфигурационном реестре. Оно не означает число запущенных/работающих Niagara Network ports.

## 7. Правило изменений

Перед изменением реализации указывать Niagara class/behavior из раздела 2, затем менять единственный канонический Rust/C путь и добавлять поведенческий тест соответствующего gate. Если код не воспроизводит указанное поведение — исправлять код или явно оставлять gate незакрытым. Не создавать альтернативную архитектуру, второй Worker, второй manager, второй Station Runtime или временную Python реализацию.
