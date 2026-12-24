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
        │   ├── BACnet/IP Port  ── IP link context ┐
        │   └── MS/TP Port      ── MS/TP link context ├─ one C BACnet worker
        │                                            ┘
        ├── Device Manager       (shared)
        ├── Point Manager        (shared)
        ├── Configuration Manager
        ├── Schedule Manager     (shared import/export)
        └── History Manager      (shared TrendLog / TrendLogMultiple)
```

- Один BacnetNetwork владеет network number и коллекцией портов.
- Каждый порт имеет отдельный port_id, transport kind, enabled state и Worker binding.
- MS/TP port имеет serial path, baud, station role/MAC, Max Master, Max Info Frames и RS-485 direction control.
- Все порты должны обслуживаться одним процессом `bacnet-c-worker`: независимые IP/MS/TP link contexts, общий BACnet Network Layer/router table и общий APDU/application state. Второй worker process для MS/TP запрещён.
- Каждый ingress PDU сохраняет `port_id` и `network_number`; маршрутизация и ответы выбирают исходный port context. PollService остаётся per-port; MS/TP использует MultiPoll-поведение.
- Rust Supervisor owns one worker lifecycle, exclusive serial leases, inherited handles, generation/epoch fencing and ingress admission. C не открывает serial path самостоятельно.
- C worker owns link/protocol I/O and codec only. Device Manager, Point Manager, station objects, history, schedule and RBAC остаются общими в Rust Station.
- HTML tree displays BacnetNetwork → Ports → IP/MS/TP port; shared managers remain attached to the BACnet Network/device/folder nodes.

## Что не переносим и что не удаляем

Не создавать отдельные BacnetMstpDeviceManager, BacnetMstpPointManager, отдельное MS/TP station tree или копии BACnet object model.

MS/TP transport implementation находится внутри `native-workers/bacnet-c-worker/src/mstp/`. Не создавать `native-workers/bacnet-mstp-c-worker/`, отдельный executable или отдельный CI workflow: это неверный параллельный путь.

Не выдавать текущий worker за работающий: main.c пока fail-closed. Реальный RS-485 HAL, exclusive Rust serial lease, RX→FSM→TX event loop, BACnet datalink/APDU integration, Supervisor lifecycle, common Data Plane, simulator и hardware acceptance остаются release gates. До их выполнения порт должен показываться как NOT_OPERATIONAL и fail closed.

## Контракт в коде

`rust/avic-engineering-core/src/bacnet_port_contract.rs` — единая модель IP/MS/TP port под BacnetNetwork. `BacnetPortDispatch` передаёт `transport` и полный MS/TP profile; одного `backend=BacnetCWorker` недостаточно, иначе link type теряется при dispatch. Это инженерная валидация, не подтверждение доступа к физическому UART.

BACnetManagerId намеренно не получает отдельный MS/TP manager: менеджеры остаются транспортно-независимыми.

### Проверка набора портов

В `bacnet_port_contract.rs` добавлен `validate_bacnet_port_set`: он проверяет непустой набор портов одного BACnet Network, уникальность `port_id` и BACnet network number, а также индивидуальную валидность каждого IP/MS/TP профиля. Это закрывает ошибку, при которой корректные по отдельности порты могли бы быть ошибочно объединены в один Network с конфликтующими идентификаторами.

Проверки покрывают смешанный IP + MS/TP набор, пустой набор, несовпадающий `network_id`, повторный `port_id`, повторный network number и повторный serial path (чтобы два MS/TP порта не претендовали на один физический UART/RS-485 ресурс). Эти тесты добавлены в исходники, но их выполнение на текущем HEAD ещё не подтверждено CI.

## Текущий integration gap (обновлено по HEAD PR #285)

Canonical Station model хранит `DriverInstance.bacnet_ports`; Device и DiscoveryObservation сохраняют `port_id`. HTML Engineering Tree показывает `BacnetNetwork → Ports → BacnetPort`; Device Manager / Point Manager общие.

**Runtime-разрыв:** Host пока выбирает `bacnet-ip` по одному `protocol` и C `main.c` вызывает глобальный `dlenv_init()`. `mstp_dlmstp_port.c` держит `static active_session`, поэтому второй MS/TP port не может быть поднят; более того, MSTP adapter не включён в runtime ingress/egress loop. Нельзя считать MS/TP или multi-port parity реализованными. Не маскировать это вторым BACnet driver.

Следующий обязательный кодовый переход:
1. Ввести доверенный Supervisor-owned BACnet Network runtime binding: один canonical driver/network identity, коллекция enabled port bindings и отдельные port leases/epochs внутри одного worker process.
2. На staged start проверить signed Station model; `BacnetPortDispatch` передаёт transport и полный профиль порта, а backend выводится из signed port transport, не из пользовательского payload или worker ответа.
3. Провести `port_id` через ingress, discovery, poll, write/readback и COV correlation; отклонять неизвестный, disabled, stale generation/epoch или чужой port.
4. Сохранить общие Device Manager, Point Manager, object identity и Station tree; IP/MS/TP — только link backends.
5. Реализовать BACnet Router Table / DNET forwarding / pending DNET queue, затем BBMD BDT и Foreign Device Table. Наличие BDT/FDT manager node не означает реализацию сетевых сервисов.
6. MS/TP остаётся NOT_OPERATIONAL и fail-closed до RS-485 HAL, exclusive serial lease, RX→FSM→TX, BACnet datalink/APDU integration, simulator и hardware acceptance.

Статус: **Station model + Tree projection implemented; port profile survives Rust dispatch; Supervisor/C multi-port runtime NOT IMPLEMENTED; Router/BBMD NOT IMPLEMENTED; MS/TP runtime NOT_OPERATIONAL.** CI для последнего HEAD ещё выполняется/ожидает запуска и не является доказательством зелёной сборки.
