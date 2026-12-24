# BACnet Network ports — Niagara behavior parity

Статус: **архитектурный контракт принят; MS/TP runtime ещё не operational**.

## Что следует из Niagara ZIP

В модуле bacnet-rt (Niagara 4.7.110.26) BACnet module зависит от platMstp-rt и platSerial-rt; в реестре типов присутствуют BacnetMstpLinkLayer, BacnetLinkLayerChoice, BacnetNetworkLayer и NetworkPort. Это показывает, что MS/TP относится к link/port layer общего BACnet stack, а не к отдельному драйверу с собственным набором менеджеров.

В модуле bacnet-wb BACnet Device Manager зарегистрирован для BacnetNetwork и BacnetDeviceFolder; Point Manager — для BacnetPointDeviceExt и BacnetPointFolder. Отдельного MS/TP Device Manager или Point Manager в этих manager registrations нет.

## Каноническая модель AVIC

```text
Station
└── Drivers
    └── BacnetNetwork
        ├── Ports
        │   ├── BACnet/IP Port  ── C BACnet/IP transport worker
        │   └── MS/TP Port      ── C MS/TP RS-485 transport worker
        ├── Device Manager       (shared)
        ├── Point Manager        (shared)
        ├── Configuration Manager
        ├── Schedule Manager     (shared import/export)
        └── History Manager      (shared TrendLog / TrendLogMultiple)
```

- Один BacnetNetwork владеет network number и коллекцией портов.
- Каждый порт имеет отдельный port_id, transport kind, enabled state и Worker binding.
- MS/TP port имеет serial path, baud, station role/MAC, Max Master, Max Info Frames и RS-485 direction control.
- Оба transport worker возвращают BACnet APDU/network observations в общий Rust BACnet runtime. Device/Point/History/Schedule objects не дублируются по транспорту.
- Rust Supervisor owns worker lifecycle, process identity, port lease, generation/epoch fencing and ingress admission.
- C workers own link/protocol I/O and codec only. MS/TP C worker does not own Device Manager, Point Manager, station objects, history, schedule or RBAC.
- HTML tree displays BacnetNetwork → Ports → IP/MS/TP port; shared managers remain attached to the BACnet Network/device/folder nodes.

## Что не переносим и что не удаляем

Не создавать отдельные BacnetMstpDeviceManager, BacnetMstpPointManager, отдельное MS/TP station tree или копии BACnet object model.

Не удалять native-workers/bacnet-mstp-c-worker/src/mstp_*.c: это transport implementation assets (frame parser, MAC/FSM, RX bridge, TX actions, config validation), необходимые для MS/TP port. Их отдельный CMake target/worker binary — изоляция transport backend, а не отдельный Niagara driver/manager.

Не выдавать текущий worker за работающий: main.c пока fail-closed. Реальный RS-485 HAL, exclusive Rust serial lease, RX→FSM→TX event loop, BACnet datalink/APDU integration, Supervisor lifecycle, common Data Plane, simulator и hardware acceptance остаются release gates. До их выполнения порт должен показываться как NOT_OPERATIONAL и fail closed.

## Контракт в коде

rust/avic-engineering-core/src/bacnet_port_contract.rs — единая модель IP/MS/TP port под BacnetNetwork, с валидацией network number, transport/config consistency, MS/TP serial path, baud, station MAC, Max Master, Max Info Frames и 8N1 framing assumption. Это инженерная валидация, не подтверждение доступа к физическому UART.

BACnetManagerId намеренно не получает отдельный MS/TP manager: менеджеры остаются транспортно-независимыми.

### Проверка набора портов

В `bacnet_port_contract.rs` добавлен `validate_bacnet_port_set`: он проверяет непустой набор портов одного BACnet Network, уникальность `port_id` и BACnet network number, а также индивидуальную валидность каждого IP/MS/TP профиля. Это закрывает ошибку, при которой корректные по отдельности порты могли бы быть ошибочно объединены в один Network с конфликтующими идентификаторами.

Проверки покрывают смешанный IP + MS/TP набор, пустой набор, несовпадающий `network_id`, повторный `port_id`, повторный network number и повторный serial path (чтобы два MS/TP порта не претендовали на один физический UART/RS-485 ресурс). Эти тесты добавлены в исходники, но их выполнение на текущем HEAD ещё не подтверждено CI.

## Текущий integration gap (обновлено по HEAD PR #285)

Canonical Station model хранит `DriverInstance.bacnet_ports`; Device и DiscoveryObservation сохраняют `port_id`. Валидация требует точную привязку к порту, если port set задан. В HTML Engineering Tree добавлены узлы `BacnetNetwork → Ports → BacnetPort`; каждый узел публикует `bacnet_port_id`, transport и enabled state. Device Manager / Point Manager остаются общими для сети. Добавлен regression test дерева для BACnet/IP port.

**Ключевой runtime-разрыв подтверждён по Host-коду:** `host_control.rs` при старте разрешает один `DriverProtocol` из `expected_identity.driver_id` (`bacnet-ip` или `bacnet-mstp`) и запускает один worker по этому профилю. В staged-start участке нет чтения `DriverInstance.bacnet_ports`, выбора backend по `port_id` или передачи port identity в Supervisor admission. Значит multi-port Station пока не запускает набор link ports как один Niagara BacnetNetwork. Не маскировать это созданием второго BACnet driver: это вернёт запрещённую дублирующую manager/device line.

Следующий обязательный кодовый переход:
1. Ввести доверенный Supervisor-owned BACnet Network runtime binding: один canonical driver/network identity, коллекция port bindings, отдельные worker leases/epochs на каждый enabled transport port.
2. На staged start проверить signed Station model, что каждый worker связан с существующим enabled `port_id`; backend выводить из signed port transport, не из пользовательского payload или worker ответа.
3. Провести `port_id` через ingress, discovery, poll, write/readback и COV correlation; отклонять неизвестный, disabled, stale generation/epoch или чужой port.
4. Сохранить общие Device Manager, Point Manager, object identity и Station tree; IP/MS/TP — только link backends.
5. Реализовать BACnet Router Table / DNET forwarding / pending DNET queue, затем BBMD BDT и Foreign Device Table. Наличие BDT/FDT manager node не означает реализацию сетевых сервисов.
6. MS/TP остаётся NOT_OPERATIONAL и fail-closed до RS-485 HAL, exclusive serial lease, RX→FSM→TX, BACnet datalink/APDU integration, simulator и hardware acceptance.

Статус: **Station model + Tree projection implemented; Supervisor multi-port dispatch NOT IMPLEMENTED; Router/BBMD NOT IMPLEMENTED; MS/TP runtime NOT_OPERATIONAL.** CI для последнего HEAD ещё выполняется/ожидает запуска и не является доказательством зелёной сборки.
