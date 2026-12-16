# BACnet: перенос поведения Niagara в нативные Rust и C

## Источник и правило переноса

Эталон: предоставленные Niagara 4.7 module XML `bacnet-rt`, `bacnet-wb`, `bacnet-ux` (версии в архиве 4.7.110.26/4.7.110.32). XML подтверждает типы, слои, менеджеры, владельцев менеджеров и разделение runtime/Workbench/UX. Он не является разрешением переносить Niagara Java runtime или создавать Java-совместимую среду. AVIC реализует независимые Rust-контракты и C protocol workers.

В доступных индексированных материалах сейчас подтверждены XML-фрагменты; байткод JAR/.class для проверки внутренней последовательности Java-методов этим документом не объявляется проверенным. Алгоритм, который нельзя доказать XML или уже проверенным BACnet behavior fixture, помечается как открытая сверка, а не как Niagara parity.

## Подтверждённая модель Niagara

| Niagara XML type / registration | Нативное AVIC представление |
|---|---|
| `BacnetNetwork`, `BacnetDeviceFolder` | Одна каноническая Rust BACnet Network и её Device folder |
| `BacnetStack`, `BacnetTransportLayer`, `BacnetNetworkLayer` | Rust-owned stack/network lifecycle и маршрутизация; C выполняет wire I/O |
| `BacnetLinkLayerChoice`, `BacnetIpLinkLayer`, `BacnetMstpLinkLayer`, `NetworkPort` | `BacnetNetworkPort` с выбором BACnet/IP или MS/TP backend |
| `BacnetDeviceManager` зарегистрирован на `BacnetNetwork` и `BacnetDeviceFolder` | Общий Rust Device Manager; discovery/acceptance не зависит от типа порта |
| `BacnetPointManager` зарегистрирован на `BacnetPointDeviceExt` и `BacnetPointFolder` | Общий Rust Point Manager |
| `BacnetDiscoverDevicesJob`, `BacnetDiscoverPointsJob`, `BacnetDiscoverSchedulesJob`, `BacnetDiscoverTrendLogsJob` | Rust job orchestration; C worker выполняет BACnet requests/decoding; Rust проверяет и фиксирует результаты |
| `BacnetScheduleImportManager`, `BacnetScheduleExportManager` | Общие Schedule Import/Export workflows |
| `BacnetHistoryImportManager`, TrendLog/TrendLogMultiple types | Общий History Manager и Rust history archive |
| `BacnetConfigManager` | Общий Config Manager для BACnet configuration objects |
| BDT/FDT managers и tables | IP-link-specific managers; не должны появляться на MS/TP port |
| BACnet FE/editors для Address, ObjectIdentifier, TimeValue, CalendarEntry, PriorityValue и др. | Rust property metadata/value model + HTML property editors; C только кодирует/декодирует протокольные типы |

## Владение и границы исполнения

1. **Rust Station/Engineering Core** владеет Network, портами, устройствами, точками, менеджерами, командами, правами, журналом, качеством и продвижением discovery из inbox в каноническое дерево.
2. **BACnet/IP C worker** выполняет UDP/IP datalink и BACnet wire operations для портов типа IP.
3. **BACnet MS/TP C worker** выполняет UART/RS-485 datalink: кадры, CRC, token passing, Poll For Master, Reply To Poll For Master, тайминги и направление передачи. Он не создаёт Network/Device/Point manager.
4. Rust Supervisor выдаёт Worker lease и generation, принимает сообщения только в рамках привязки `network_id + port_id + generation`, управляет start/stop и admission.
5. HTML5 дерево отображает Rust canonical model. UI не синтезирует устройства из сырых C discovery payloads и не вызывает C worker напрямую.

## Реализованный в этой итерации контракт маршрутизации

В `bacnet_port_contract.rs` и `bacnet_manager_contract.rs` добавлены:

- `BacnetPortWorkerBackend::{BacnetIpCWorker, BacnetMstpCWorker}`;
- `BacnetPortDispatch` с `network_id`, `port_id`, `network_number` и выбранным backend;
- `dispatch_for_port()`: отключённый порт не диспетчеризуется; некорректная конфигурация отклоняется; IP и MS/TP выбирают разные C transport workers;
- тесты, доказывающие, что два разных порта одной Network направляются в разные C backends, сохраняя общий `network_id`, а disabled/invalid port fail closed.
- `resolve_manager_port_dispatch()`: проверяет, что manager действительно зарегистрирован на Niagara-владельце и поддерживает операцию, затем связывает её с выбранным port/backend; например общий Device Manager + DiscoverDevices + MS/TP port → MS/TP C backend, IPC command kind остаётся `discover`.

Это контракт выбора транспорта, а не утверждение о завершённом запуске MS/TP worker. Он ещё должен быть подключён к Station Model, Supervisor provisioning, IPC scope, API и HTML tree.

## Поведенческие сценарии, обязательные для parity

### Device Manager
- Discover devices по выбранному Network/Port.
- Сохранять исходный port/network маршрут и BACnet address в discovery observation.
- Показывать конфликт Device Instance с разными адресами как конфликт, а не объединять молча.
- Learn/accept — отдельное авторизованное действие; только после acceptance создаётся canonical Device.
- Повторное discovery обновляет evidence/diagnostics, не создавая дубликат.

### Point Manager
- Learn object list, затем properties/facets/array elements/priority array.
- Сохранять object type, instance, property id, array index и BACnet datatype metadata в source binding.
- Учитывать read-only/read-write и поддержку конкретного свойства устройством.
- Коммуникационная ошибка не превращается в валидное значение и не стирает последнюю корректную точку без политики качества.

### Schedule Manager
- Discover Schedule/Calendar objects и импортировать Weekly_Schedule, Exception_Schedule, Schedule_Default по revision и поддерживаемым свойствам.
- Разбирать TimeValue, CalendarEntry, SpecialEvent и object-property references с сохранением типов и порядка.
- Export — отдельная команда с RBAC, audit, priority/interlock и readback; один сформированный write plan не считается исполненным export.

### History Manager
- Обнаруживать TrendLog и TrendLogMultiple, читать Log_Buffer через ReadRange страницами.
- Проверять sequence continuity, first/last flags, timestamp, status flags и тип записи.
- Импорт истории в Rust archive идемпотентен по устойчивой идентичности записи; gap/overflow виден, не маскируется.

### MS/TP link layer
- RX parser валидирует preamble, frame length, header/data CRC до подачи события в MAC FSM.
- MAC FSM обрабатывает Token, Poll For Master, Reply To Poll For Master, Test Request/Response, Data Expecting/Not Expecting Reply, token retry и no-token recovery.
- Таймеры идут от monotonic clock; RS-485 DE/RE управляется выбранным HAL; write-complete/turnaround учитываются перед приёмом.
- STOP от Supervisor обрабатывается неблокирующе; worker завершает допустимую передачу, закрывает serial lease и подтверждает тот же lifecycle attempt/generation.
- До завершения serial lease, HAL, RX→FSM→TX, BACnet NPDU/APDU, IPC lifecycle и simulator/hardware tests production MS/TP остаётся fail-closed.

## Следующие интеграционные gates

- [ ] Multi-port BACnet Network в canonical Station Model; backward-compatible migration старых transport binding.
- [ ] `port_id` в device/discovery identity и trusted Host injection.
- [ ] Supervisor routing и Data Plane admission по network/port/generation.
- [ ] BACnet/IP и MS/TP C worker имеют один manager catalog и одинаковые engineering job contracts.
- [ ] HTML tree: Network → Ports (IP/MS/TP) и Network → Device Manager → Devices → Point Manager; никаких transport-specific Device/Point managers.
- [ ] Rust/C golden vectors для datalink frame, APDU payloads и typed property values.
- [ ] Simulator E2E отдельно для IP и MS/TP; Linux/Windows build/test; реальный RS-485 hardware acceptance.
- [ ] Schedule import/export, history import и command write workflow проверены отдельно, не по наличию manager descriptor.

Никакой процент готовности не выставляется по одному наличию типов/файлов. Каждый gate закрывается проверяемым кодом и тестовым evidence.
