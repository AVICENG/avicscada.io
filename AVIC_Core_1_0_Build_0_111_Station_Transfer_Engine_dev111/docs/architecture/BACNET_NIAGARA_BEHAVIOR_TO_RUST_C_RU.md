# BACnet: перенос поведения Niagara в нативные Rust и C

## Источник и правило переноса

Эталон: предоставленные Niagara 4.7 module XML `bacnet-rt`, `bacnet-wb`, `bacnet-ux` (версии в архиве 4.7.110.26/4.7.110.32). XML подтверждает типы, слои, менеджеры, владельцев менеджеров и разделение runtime/Workbench/UX. Он не является разрешением переносить Niagara Java runtime или создавать Java-совместимую среду. AVIC реализует независимые Rust-контракты и C protocol workers.

Для этой итерации дополнительно распакованы и проверены bacnet-rt.jar и bacnet-wb.jar из пользовательского niagara.zip (42,7 MB). Сверены сигнатуры и bytecode методов BBacnetDiscoverDevicesJob, BBacnetDiscoverPointsJob, BBacnetDeviceManager, BacnetDeviceLearn, BBacnetPointManager, BBacnetMstpLinkLayer, BBacnetScheduleImportExt, BBacnetScheduleExport и BBacnetHistoryImport. Ниже разделены подтверждённые действия классов и ещё не перенесённые детали.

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

## Результаты сверки JAR/.class: Device Discovery и Point Discovery

### BBacnetDiscoverDevicesJob (bacnet-rt.jar)

Подтверждено байткодом run(), receiveIAm() и addDevice():

- Job должен запускаться через BacnetNetwork.submitDeviceManagerJob(); прямой запуск без network context завершается ошибкой.
- На время discovery регистрируется IAmListener.
- Для режима all-networks отправляется global-broadcast Who-Is; при заданном диапазоне Device Instance Who-Is включает inclusive low/high.
- Для выбранных network numbers отправляется Who-Is по каждому выбранному network; входящий I-Am повторно фильтруется одновременно по Device Instance и network number.
- При принятом I-Am Niagara находит NetworkPort по BACnet network number и определяет тип link address из реального link layer (IP/Ethernet/MS/TP). Выбор транспорта — свойство порта, а не отдельного Device Manager.
- Во время сбора I-Am дубликат определяется по Device Instance; повторный ответ помечается duplicate. Learn table отдельно показывает network и address, поэтому AVIC сохраняет оба значения и не сливает адреса без диагностики.
- После сбора discovery читает метаданные устройства отдельными свойствами: object name, vendor/model, vendor id, max APDU, segmentation, object-list size, character set, firmware revision и application software version. Ошибки чтения не превращаются в выдуманные значения.
- BacnetDeviceLearn предоставляет таблицу кандидатов и match/existing checks; discovery не равен автоматическому принятию в Station.

AVIC: Rust BacnetDeviceDiscoveryFilter реализует all-networks/selected-networks и inclusive instance range; C worker выполняет Who-Is/I-Am и чтение свойств; Supervisor инжектирует network_id/port_id/generation; Rust сохраняет duplicate/address evidence и управляет отдельным Accept.

### BBacnetDiscoverPointsJob (bacnet-rt.jar)

Подтверждено байткодом discoverProperties(), doDiscoverFacets() и doCheckForPriorityArray():

- Перед чтением свойств проверяется ReadPropertyMultiple в Protocol Services Supported.
- Если RPM не поддерживается, RPM завершается исключением, ответ отсутствует или ответ содержит error для required property list, Niagara переходит к чтению required properties по отдельности.
- При успешном RPM результаты обрабатываются по каждому property: ошибки доступа представлены в Learn result как error/status, а не как валидное значение.
- Facets вычисляются через BACnet property metadata; если PropertyInfo.facetControl равно no, facet не назначается.
- Отдельная проверка Priority_Array запускается для object type 2 (Analog Output), 5 (Binary Output) и 19 (Multi-state Output). Это наличие приоритизированного командного массива, но само по себе не заменяет проверку Present_Value, Out_Of_Service, права записи и успешного readback.
- Array properties раскрываются в дочерние элементы с индексом; type/shape/metadata должны сохраняться в Point binding.

AVIC уже имеет C RPM plan, typed codec и Rust property metadata. Нужно проверить fallback не только при неподдерживаемом RPM, но и при error/null/partial result; сохранять property-level error и array-index semantics.

### BBacnetMstpLinkLayer (bacnet-rt.jar)

.class подтверждает свойства portName, mstpTrunk, baudRate, mstpAddress, maxMaster, maxInfoFrames, supportExtendedFrames, usageTimeout и lifecycle started/stopped/linkCommStart/linkCommStop. Класс использует Niagara platform MSTP service и listener callback receiveFrame. MS/TP — link-layer backend внутри BACnet stack/network. AVIC реализует настройки и lifecycle в C/HAL + Rust Supervisor, не создаёт MS/TP Device/Point managers.

### Менеджеры Workbench (bacnet-wb.jar)

BBacnetDeviceManager наследует общий BDeviceManager и создаёт Model/Controller/Learn/State; BBacnetPointManager наследует общий BPointManager. Это подтверждает единый manager lifecycle с BACnet-специфичными таблицами и контроллерами, а не отдельную страницу discovery или отдельные managers для IP/MS/TP.

### Что ещё требует bytecode-level сверки

- Полный набор BBacnetDiscoverPointsJob array/constructed/choice branches и правила facets для каждого ASN type.
- Точные state transitions, retry/timeout и table columns BBacnetDeviceManager / BBacnetPointManager.
- Schedule import/export constructed-value semantics (Weekly_Schedule, Exception_Schedule, TimeValue, SpecialEvent, CalendarEntry) и revision gates.
- TrendLog/TrendLogMultiple ReadRange pagination, rollover, timestamp/status interpretation.
- Полный MS/TP frame timing/CRC and platform-service contract.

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

### BBacnetHistoryImport: ReadRange pagination (bytecode verified)

По `BBacnetHistoryImport.importHistoryData()` и `BacnetTrendLogUtil.incrementSequenceNumber()`:

- При `maxRecordsPerRequest = 0` Niagara использует 10 записей; размер страницы ограничивается конфигурацией.
- Если `alwaysRequestByReferenceTime` включён, сразу выбирается `RR_BY_TIME` (range type 7).
- Для protocol revision ниже 3 используется legacy range type 4.
- Для revision 3+ по умолчанию используется `RR_BY_SEQUENCE` (range type 6), начиная с `determineNextIndex()`; учитываются `Total_Record_Count` (145), `Record_Count` (141), круговой буфер и пропущенные/перезаписанные sequence numbers.
- Только `RejectException` с reject reason 6 переключает sequence-запрос на reference-time и устанавливает постоянный для данного импорта флаг `alwaysRequestByReferenceTime`; остальные Reject не вызывают такой fallback.
- После ACK: пустой/null item data завершает импорт; повтор идентичного ACK защищает от бесконечного цикла. Продолжение требуется, если `MoreItems` либо не установлен `IncludesLastItem`.
- Первый sequence берётся из ACK; если стек вернул -1, Niagara вычисляет его как следующий после последнего обработанного. Последний sequence страницы фиксируется как first sequence + число записей - 1 с циклическим переходом sequence number.
- ReferenceTime после страницы обновляется timestamp последней записи; следующий запрос использует обновлённое время. Каждая запись преобразуется в Niagara HistoryRecord, проходит `correctTimestamp()` и добавляется в archive.

Реализация AVIC обновлена после сверки bytecode:

- C `read_history` принимает `range_mode=sequence|time`; для `time` формирует `RR_BY_TIME` и BACnet DateTime. В sequence-запросе допускается передать ReferenceTime как fallback anchor.
- Rust Engineering API принимает необязательные `range_mode` и `reference_time`. Если ReferenceTime не задан, берёт timestamp последней импортированной записи этого TrendLog; если архива ещё нет или дата wildcard/невалидна — использует Niagara default UTC epoch (1970-01-01).
- Если sequence-запрос возвращает именно `BACNET_REJECT` с `reject_reason=6`, Rust повторяет запрос как `RR_BY_TIME` с тем же ReferenceTime. Другие Reject и Abort не запускают fallback. После fallback все следующие страницы текущего импорта идут по времени. Ответ API отмечает `used_reference_time_fallback`.
- Rust продолжает ReadRange по `MoreItems || !IncludesLastItem`, обновляет sequence с циклическим переходом 1..UINT32_MAX и ReferenceTime по timestamp последней записи. Повтор идентичного ACK останавливает цикл, чтобы не зациклиться.
- За один API вызов выполняется не более трёх страниц; если устройство сообщает, что данные продолжаются, ответ возвращает `has_more_pages`, `next_first_sequence` и `next_reference_time`. Все страницы должны иметь одну runtime generation; архивное продвижение выполняется после проверки и сбора страниц.

Оставшиеся отличия от Niagara:
- `alwaysRequestByReferenceTime` пока не сохраняется как постоянная настройка TrendLog между отдельными запусками импорта.
- Niagara `determineNextIndex()` сначала читает `Total_Record_Count` (145) и `Record_Count` (141), затем корректирует ожидаемый sequence с учётом кругового буфера и уже перезаписанных записей. AVIC пока продолжает от последнего sequence, возвращённого ReadRange, с rollover 1..UINT32_MAX; начальная ring-buffer reconciliation по 145/141 ещё не подключена.
- Для protocol revision ниже 3 Niagara использует legacy range-by-position (range type 4). AVIC сейчас реализует sequence/time modes, но не legacy position mode.
- Предел в три страницы — AVIC safety bound, а не Niagara property. Возобновление после `has_more_pages` должно передавать возвращённые курсоры.

Поэтому parity по History Import остаётся частичной.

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


### BBacnetPoll / BBacnetMultiPoll: Rust scheduler contract

По bytecode BBacnetPoll, BBacnetBalancedPollOrder, BBacnetMultiPoll добавлен нативный Rust contract в avic-engineering-core/src/bacnet_manager_contract.rs:

- TuningPolicy defaults: Fast 1 s, Normal 5 s, Slow 30 s.
- PollList группируется по BACnet Device Instance даже если точки одного устройства перемежаются точками других устройств; разные Device Instances не смешиваются. При превышении negotiated payload budget создаётся следующий PollList того же устройства; budget — min(local_max_apdu, remote_max_apdu) - 5.
- Каждый проход проверяет Fast → Normal → Slow; из каждой due-очереди выбирается не более одного PollList, round-robin cursor двигается на следующий список. Время следующего прохода рассчитывается как now + max(rate / queue_size - measured_poll_duration, 0); измеренная длительность обработки PollList передаётся через record_poll_duration(). Это не elapsed wall-clock с предыдущего запуска. Используется Niagara look-ahead 5 ms.
- pollNow представлен отдельным DIBS LIFO stack, чтобы принудительные чтения имели приоритет над обычными очередями.
- Опциональный BalancedPollOrder перемежает PollList по BACnet network number round-robin.
- При splitCount=0 первая неудачная многоточечная PollList делится на две меньшие группы для retry.

Добавлены unit tests для ставок, группировки по Device Instance/APDU budget, balanced order, DIBS LIFO, порядка bucket и split policy.

**Граница готовности:** Rust PollScheduler теперь принадлежит Station Runtime; Station Control owner thread автоматически снимает due PollList в bounded outbox, а `StationRuntimeControlClient::take_due_bacnet_poll_lists()` отдаёт их Host стороне. `queue_bacnet_poll_now()` проходит через owner thread и DIBS. Это закрывает периодический timer → scheduler → bounded outbox и force-read enqueue, но Host Control пока ещё должен связать outbox с активным BACnet Worker session и выполнить реальный IPC dispatch; точечное обновление Point Runtime после результата также требует отдельной интеграции. Добавлена C Worker команда `poll_batch`: одна команда принимает PollList только одного Device Instance, выполняет RPM либо выбранный Rust режим ReadProperty, проверяет упорядоченные object/property/index ответы и возвращает per-point status/value/error. Команда проходит через Rust Host Control с bounded payload/result validation; `poll_batch` включён в read-only Worker allowlist. Это закрывает IPC batch execution path, но ещё не означает, что периодический polling запущен автоматически из Station Runtime.


### BBacnetProxyExt: COV subscription state contract

По bytecode BBacnetProxyExt.doSubscribeCov() и BBacnetTuningPolicy добавлен нативный Rust state contract:

- Default policy: useCov=false, useConfirmedCov=true, covSubscriptionLifetime=15 min.
- Numeric state mapping сохранён: 0 Unsubscribed, 1 Polled, 2 COV, 3 COV_PENDING, 4 PolledAfterCovFailure, 5 COV renewal/pending.
- При включённом COV состояния 0/1 переходят в pending и ставят SubscribeCOV в очередь; состояние 2 переходит в renewal-pending; уже ожидающий запрос не дублируется.
- Успешная подписка переводит состояние в COV и назначает renewal через половину lifetime, но не раньше 5 минут; lifetime <= 0 использует 24 часа.
- Ошибка подписки переводит точку обратно на polling и назначает retry через 10 секунд.

**Граница готовности:** реализованы Rust policy/state-transition contract и unit tests. C Worker пока не выполняет полноценные SubscribeCOV/ConfirmedCOV/UnconfirmedCOV/CancelCOV транзакции; runtime timer, renewal fencing, COV notification decode, process-restart recovery и simulator coverage остаются открытыми gates. Это не production COV.


### Host Control: Reject 9 immediate fallback

При операции poll_bacnet_batch Rust Host Control теперь распознаёт только сочетание BACNET_REJECT + reject reason 9 и повторяет тот же device-scoped PollList с use_rpm=false (ReadProperty по отдельным точкам). Reject reason 1 не подменяется этим fallback: он остаётся отдельным путём уменьшения APDU на 5 байт и повторного разбиения списка по Niagara bytecode. Проверка discriminator покрывает Reject 9, Reject 1, Abort и отсутствие reject metadata.

Граница: немедленный retry Reject 9 реализован; сохранение rpmOk=false для конкретного Device Instance между периодическими циклами и Rust-owned Reject 1 APDU/split retry ещё требуют подключения к Station Runtime capability state. Scheduler outbox пока не имеет production dispatcher, который преобразует canonical BacnetProxyExt в worker batch и применяет результат к Point Runtime.

### BBacnetDevice.poll(): per-device RPM reject recovery

The Rust manager contract now models Niagara's device-scoped RPM degradation:

- Reject reason 9 (unrecognized service) disables RPM only for that remote Device and routes subsequent polls to ReadProperty.
- Reject reason 1 (buffer overflow) reduces that Device's effective APDU ceiling by 5 bytes and requests a smaller retry/split; at 50 bytes or below RPM is disabled and polling falls back to ReadProperty.
- Other Reject reasons do not trigger this automatic fallback.
- The RPM capability is per remote Device, not global to the BACnet network.

**Boundary:** Rust policy/unit coverage and C `poll_batch` typed Reject/Error/Abort metadata now exist; Host Control preserves typed RPM batch errors for the caller. Reject 9/1 recovery is not yet applied by a live Station Runtime polling loop, and per-device capability/APDU persistence, automatic PollList splitting/retry and periodic queue lifecycle remain open.


### Проверка полного CI — 2026-12-16

Последний полный прогон подтвердил BACnet/IP Worker, BACnet MS/TP Worker, Architecture Gate, Rust-only Release Guard и HTML5 Engineering Tree CI. Выявленные ошибки Rust-компиляции и форматирования исправлены в последующих коммитах; результат повторного CI на исправленном HEAD должен быть подтверждён отдельно. MS/TP аппаратный UART/RS-485 и end-to-end обмен остаются отдельным аппаратным критерием приёмки.
