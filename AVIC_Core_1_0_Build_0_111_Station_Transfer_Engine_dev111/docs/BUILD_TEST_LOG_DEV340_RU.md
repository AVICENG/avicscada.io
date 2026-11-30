# DEV340 — журнал аудита миграции DriverManager

## Проверенные факты

- DriverManagerService создаёт NativeWorkerPointAdapter для Modbus TCP/RTU, BacnetCWorkerPointAdapter для BACnet/IP и MqttCWorkerPointAdapter для MQTT.
- NativeDriverWorker напрямую вызывает subprocess.Popen, создаёт stdout/stderr reader threads, владеет pipe handles и завершает процесс.
- BACnet adapter содержит собственные _spawn_worker и _recover_worker.
- Modbus adapter содержит _ensure_worker_available и restart retry.
- MQTT adapter содержит _schedule_restart и _restart_worker_if_due.
- NativeDriverWorker.start() отправляет legacy initialize без handshake_version=1, ожидает initialized, затем сам выполняет configure/start.
- Поэтому READY-gated heartbeat DEV338/DEV339 пока не является production watchdog C Worker.
- Rust WorkerSupervisor пока library без production host/control endpoint; watchdog_tick() должен вызываться внешним host.
- Rust restart spawn пока не выполняет configure/start bootstrap; это обязательная часть следующей реализации.

## Решение

DEV340A должен создать независимый Rust Supervisor Host, локальный защищённый control plane и Python Supervisor Client. Процесс C Worker, pipe handles, heartbeat, generation и recovery принадлежат только Rust. Python остаётся владельцем DriverInstance, конфигурации, bindings, Point Runtime, quality и audit.

Миграция по протоколам: Modbus TCP → Modbus RTU → BACnet/IP → MQTT. KNX/XKNX отдельно. Legacy Python launcher/recovery удалять только после полной parity и E2E acceptance.

## Статус

DEV340 — аудит и план. Код миграции не заявляется реализованным. Требуются отдельные implementation PR, CI Linux/Windows, simulator/fault-injection и hardware acceptance.
