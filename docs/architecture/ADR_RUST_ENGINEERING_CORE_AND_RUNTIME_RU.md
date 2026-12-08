# ADR: Rust Engineering Core и Station Runtime

**Статус:** обязательный архитектурный постулат AVIC.

## Целевой стек

- **Rust** — Engineering Host, canonical Engineering Core, API, Security, Project Store, компилятор, Station Runtime, FBD Scheduler, Point/Signal Runtime, Command Engine, Alarm/Event, History, Scheduler и Deployment.
- **C** — изолированные протокольные I/O Workers. Их процессами, watchdog, timeout, restart, fencing и graceful stop управляет только Rust Supervisor.
- **HTML5/CSS/JavaScript** — новый Engineering Workbench. Клиент работает через версионированный Rust Engineering API.

Никаких вторых серверных или исполнительных контуров. Один canonical engineering model, один Station Artifact, один владелец runtime state.

## Инженерная модель и Workbench

Workbench строится как новый HTML5-клиент с UX-ориентиром Niagara 5: project/station tree, tabs, context actions, inspector, FBD/Wiresheet, Graphics, Alarms, History, Schedules, Driver Manager. Поддерживаются RU/EN, resizable panes, keyboard navigation и единые права доступа.

Все изменения модели проходят через Rust API, валидацию и transactional store. UI не является владельцем инженерных данных и не содержит бизнес-правил, которые должны исполняться на контроллере.

## Runtime и Supervisor

- Rust Station Runtime владеет FBD Scheduler и Point/Signal Runtime.
- Rust Supervisor — единственный владелец процессов C Workers.
- Control Plane отделён от Data Plane.
- Worker telemetry поступает непосредственно в Station Runtime через IPC/shared-memory/ring-buffer contract; Supervisor не находится в hot data path.
- Команды проходят единый Command Gateway/Engine: access lease, priority arbitration/fencing, generation, quality и interlock.
- ACK/NACK отделён от физического readback.
- Deployment использует Artifact ID/Generation и двухфазные stage/activate операции.

## HA и отказоустойчивость

Active generation/epoch fencing обязателен. Резервирование выполняется на уровне объектов между Ethernet-связанными контроллерами; serial/RS-485 устройства могут быть распределены между станциями. Failover не должен создавать два активных владельца одного объекта или обходить Command Engine.

## Критерии принятия

1. Rust Host запускается как самостоятельное приложение на Windows и Linux.
2. Security, session lifecycle, RBAC, CSRF, audit и recovery работают без обходных identity paths.
3. HTML5 Workbench выполняет операции только через Rust API.
4. Supervisor lifecycle и Worker Data Plane проходят fault-injection и restart tests.
5. Station Runtime исполняет FBD и point updates с generation/quality/interlock semantics.
6. Deployment и HA подтверждены end-to-end на Windows и Linux.

Наличие отдельных crates или UI экранов не считается доказательством готовности всей функции.
