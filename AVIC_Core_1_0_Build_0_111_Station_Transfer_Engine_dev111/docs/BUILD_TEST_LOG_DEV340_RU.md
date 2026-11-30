# DEV340-A — журнал аудита и проектирования

## Проверено
- DriverManagerService lifecycle start/stop.
- NativeDriverWorker process ownership and IPC.
- Modbus, BACnet, MQTT adapter factories.
- Rust crate Cargo manifest and public WorkerSupervisor API.
- Existing integration design and DEV219 tests.

## Установлено
- Python NativeDriverWorker calls subprocess.Popen and owns process pipes/readers/shutdown.
- Recovery is also duplicated in adapters: Modbus _ensure_worker_available(), BACnet per-device restart/generation maps, MQTT restart loop/health probe. These must become status observers, not competing process owners, after migration.
- BACnet currently has one C Worker per (host, UDP port, device instance) key, while Modbus and MQTT are one Worker per DriverInstance. Preserve these isolation boundaries.
- Rust WorkerSupervisor is currently a library API only.
- No Rust host binary/service, local control endpoint, Python client or Core reattach/reconciliation exists.
- DEV219 test records absence of Rust registration; it does not prove migration.

## Решения
- Separate long-lived Rust Runtime host, independent of Python Core.
- Linux Unix domain socket; Windows named pipe with explicit DACL.
- Separate C Worker IPC and Python-to-host control API.
- Rust owns C Worker processes; Python owns DriverInstance and Point Runtime.
- Core restart reattaches to existing generation; no duplicate spawn and no Python fallback.
- First migration is Modbus TCP, then BACnet, then MQTT.
- Keep NativeDriverWorker until full adapter parity and fault acceptance.

## Проверки
- This is source audit and design only; no runtime implementation tests are claimed.
- DEV339 Rust CI Linux/Windows passed: 47 tests per platform, fmt and Clippy passed.
- DEV339 full AVIC Core CI was still running when this journal was prepared; Python matrix not yet fully completed.

## Ограничения
- Host/service and local IPC endpoint not implemented.
- No Python client or Core reconnect/reconciliation.
- No real Modbus/BACnet/MQTT ownership migration.
- No power-cycle, Core restart, host restart or orphan-process acceptance for new host.

## Статус
DEV340-A audit/design. Not production-ready; C Worker ownership remains in Python.
