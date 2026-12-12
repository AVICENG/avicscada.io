# ADR: Protocol Drivers — C Workers под Rust Supervisor

**Статус:** обязательная архитектура протокольного слоя AVIC.

## Решение

1. Все протокольные I/O Workers реализуются как независимые C executables.
2. Rust Supervisor — единственный владелец запуска, остановки, watchdog, timeout, restart, process identity и fencing Workers.
3. Rust Station Runtime принимает телеметрию напрямую через согласованный IPC/Data Plane contract.
4. Engineering Workbench конфигурирует драйверы через Rust Engineering API.
5. Ни один драйвер не имеет собственного конкурирующего lifecycle owner или обходного пути к командам.

## Границы

- **Control Plane:** Engineering API → Rust Supervisor → lifecycle Worker.
- **Data Plane:** C Worker ↔ Station Runtime через UDS/named pipes/shared memory/ring buffer.
- Supervisor не маршрутизирует высокочастотные значения и не становится посредником Data Plane.
- Команды идут через Rust Command Gateway/Engine и обязательные проверки lease, arbitration, generation, quality и interlock.
- Worker ACK/NACK не подменяет физический readback.

## Протокольные семейства

- BACnet/IP и BACnet MS/TP — отдельные C Workers.
- Modbus TCP/RTU — C Workers с общим строгим contract и раздельными транспортными адаптерами.
- KNXnet/IP — C Worker; первая функциональная ступень: Tunneling и Routing over Ethernet.
- SNMP — отдельный C Worker; SET запрещён до полной интеграции с Command Engine.
- MQTT — отдельный C Worker; TLS, SecretStore, bounded queues, reconnect и store-and-forward имеют самостоятельные acceptance gates.
- OPC UA и дополнительные протоколы подключаются тем же worker contract.

## Обязательный Worker contract

Каждый Worker обязан иметь:
- versioned config schema и строгую валидацию;
- handshake с аутентификацией процесса и generation/epoch fencing;
- bounded IPC queues и backpressure;
- монотонные deadlines, cancellation и graceful stop;
- явные quality/status/error semantics;
- discovery с provenance/confidence, без догадок о модели и производителе;
- telemetry schema и подтверждённый mapping в canonical Point model;
- C unit/integration tests и Rust Supervisor end-to-end tests.

## Запрещённые архитектурные обходы

- запуск и контроль Worker процессов из Workbench;
- прямой доступ Worker к canonical Project Store;
- передача команд мимо Command Gateway/Engine;
- использование Supervisor как hot telemetry relay;
- два активных владельца одного устройства или объекта;
- guessed manufacturer/model/device identity;
- production acceptance только по наличию executable без lifecycle, data-plane и fault-injection tests.

## Критерии принятия

Каждый протокол принимается отдельно после C tests, Rust lifecycle tests, Windows/Linux build, discovery acceptance, telemetry integration, graceful stop/restart и negative/fault-injection coverage. Не реализованные возможности не объявляются готовыми.
