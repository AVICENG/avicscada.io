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

## Важный текущий integration gap

Новый port contract пока является отдельным валидируемым engineering contract, а не завершённой миграцией Station model. Текущий `station_model::DriverInstance` всё ещё хранит один `TransportBinding`; существующие BACnet/IP API и HTML5 discovery path выбирают драйвер по transport kind. Поэтому нельзя считать, что IP и MS/TP уже представлены как несколько портов одного сохранённого BACnet Network.

Следующий обязательный кодовый переход:
1. Добавить порты в canonical Station Network/driver model с обратной совместимостью сериализации и явным schema migration.
2. Привязать каждое устройство и discovery observation к конкретному `port_id`, сохранив общий BACnet driver/network identity.
3. Передавать port binding в Rust Supervisor; IP и MS/TP выбирают разные C transport workers, но один BACnet manager dispatch и общую модель устройств/точек.
4. Обновить Engineering API, canonical tree API и HTML5 tree так, чтобы Ports были дочерними элементами BacnetNetwork, а менеджеры не размножались.
5. Только после этого подключать MS/TP C worker lifecycle: RS-485 HAL, exclusive serial lease, RX→FSM→TX, BACnet datalink/APDU, authenticated Data Plane, simulator и hardware acceptance.

До завершения этих пунктов данный документ фиксирует целевую структуру и валидационный контракт; он не утверждает, что полная Niagara-подобная multi-port runtime уже подключена.
