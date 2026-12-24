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

Port contract уже включён в canonical `station_model::DriverInstance.bacnet_ports`; `Device.port_id` и `DiscoveryObservation.port_id` сохраняют транспортную provenance. Валидация проверяет принадлежность портов одному Network, уникальность `port_id`/network number/serial path и существование ссылки на порт. В PR #285 дополнительно введено обязательное указание `port_id` для каждого Device и discovery observation, если у BACnet driver настроен хотя бы один порт; legacy-документы без port set сохраняют прежнюю совместимость.

Это закрывает конфигурационную идентичность портов, но **не доказывает runtime dispatch**. У DriverInstance остаётся legacy `TransportBinding` для обратной совместимости; необходимо подтвердить, что Host/Supervisor выбирает C backend по конкретному `port_id`, а не только по этому общему transport binding. Не найдено достаточного evidence, что HTML tree уже отображает Ports как дочерние элементы BacnetNetwork и что device discovery/write/poll/COV сохраняют port provenance на всём пути.

Следующий обязательный кодовый переход:
1. Провести `port_id` через API → Host → Supervisor lease/generation → выбранный C transport worker; не принимать transport/port identity от недоверенного Worker.
2. Привязать ingress, discovery, poll, write/readback и COV response к тому же `port_id`; отклонять неизвестный/отключённый порт.
3. Обновить Engineering API, canonical tree API и HTML5 tree так, чтобы Ports были дочерними элементами BacnetNetwork, а Device/Point managers оставались общими.
4. Закрыть MS/TP C worker lifecycle: RS-485 HAL, exclusive serial lease, RX→FSM→TX, BACnet datalink/APDU, authenticated Data Plane, simulator и hardware acceptance.
5. Отдельно реализовать Router Table / DNET forwarding / pending DNET queue, а затем BBMD BDT и Foreign Device Table; не считать port model реализацией BACnet routing или BBMD.

До выполнения этих пунктов multi-port модель считается **configuration-modelled, runtime-not-closed**. MS/TP port должен оставаться NOT_OPERATIONAL и fail-closed, пока реальный транспорт и Supervisor admission не подтверждены.
