# DEV340 — журнал аудита и проектирования интеграции

## Что проверено

- DriverManagerService и его lifecycle start/stop.
- NativeDriverWorker process lifecycle и IPC queues.
- Modbus, BACnet, MQTT adapter factories.
- Rust crate API и Cargo manifest.
- Existing Rust Supervisor integration document and DEV219 tests.

## Установлено

- Python NativeDriverWorker вызывает subprocess.Popen и владеет pipes/reader threads/process shutdown.
- DriverManager создаёт и управляет адаптерными sessions.
- Rust WorkerSupervisor существует как library API; Cargo manifest пока не объявляет host binary.
- Нет local control endpoint, service daemon, Python client или Core reattach protocol.
- Тест DEV219 закрепляет отсутствие Rust registration, не факт интеграции.
- Existing architecture document уже описывает целевой процесс, но текущая реализация до него не дошла.

## Архитектурные решения для следующего этапа

- Отдельный долгоживущий Rust Runtime host, не дочерний процесс Python Core.
- Linux Unix domain socket; Windows named pipe с DACL. Не loopback TCP.
- Раздельные протоколы C Worker IPC и Python-to-host control API.
- Host owns process and mutable WorkerSupervisor state; Python owns DriverInstance and Point Runtime.
- Core restart must reattach to current host worker; no duplicate StartWorker and no automatic Python fallback.
- First migration is Modbus TCP only, then BACnet, then MQTT.
- Keep legacy launcher until all C adapters pass parity and fault tests.

## Тесты

- Это аудит кода и контрактный дизайн. Runtime implementation tests не заявляются.
- DEV339 Rust CI Linux/Windows: passed (47 tests per platform, fmt and Clippy passed).
- DEV339 full AVIC Core CI: still running at time of journal update; Python matrix not yet fully completed.

## Ограничения

- Host/service and local IPC endpoint not implemented.
- No Python client or Core reconnect/reconciliation.
- No real Modbus/BACnet/MQTT ownership migration.
- No power-cycle, Core restart, host restart or orphan-process acceptance for the new host.

## Статус

DEV340-A audit/design. Not production-ready; no C Worker process ownership has moved from Python.
