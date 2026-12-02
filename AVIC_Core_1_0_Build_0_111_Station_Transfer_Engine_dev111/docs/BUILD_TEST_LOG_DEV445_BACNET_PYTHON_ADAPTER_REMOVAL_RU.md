# DEV445 — удаление legacy Python BACnet/IP runtime adapter

Дата: 2026-12-02  
PR: #145 (Draft)  
Базовый этап: DEV443/444 Rust Host Control lifecycle  
Статус: SOURCE CHANGES COMMITTED / EXACT-HEAD TESTS PENDING

## Решение

Legacy Python BACnet/IP adapter удалён из production source. BACnet/IP не должен запускаться, опрашиваться или публиковаться через Python DriverManager. Runtime ownership закреплён за Rust Host Control → Rust WorkerSupervisor → BACnet/IP C Worker.

Это fail-closed cutover. До реализации BACnet Data Plane → Rust Station Runtime телеметрия не считается подключённой; старый Python путь не сохраняется как fallback.

## Удалено

- `avic_core/drivers/bacnet_c_worker_adapter.py` — adapter, который создавал NativeDriverWorker, запускал C Worker через Python subprocess, выполнял polling, typed conversion, Status_Flags, quality/alarm mapping и публикацию в Python Point Runtime.
- `avic_core/network/bacnet_ip.py`, `bacnet_properties.py`, `trend_iq3.py` — прежний Python BACnet/IP socket client, ReadProperty/Object_List reader и Trend IQ3 orchestration.
- Прямые Python BACnet UI routes: `/api/network/bacnet/discover`, `/api/network/bacnet/inspect`, `/api/engineering/devices/{device_id}/read-values`, `/api/projects/stations/devices/import` переведены в явный HTTP 503 fail-closed до готовности Rust discovery/Runtime.
- Source and generated UI copies are synchronized; BACnet discovery/polling capability manifest now explicitly reports Python path disabled.
- `tests/test_bacnet_c_worker_adapter_dev281.py`, `test_bacnet_c_worker_manager_dev281.py` — тесты удалённой фабрики/адаптера.
- `tests/test_bacnet_ip_client.py`, `test_bacnet_property_reader.py`, `test_bacnet_device_inspector_dev33.py`, `test_bacnet_rpm_dev224.py` — тесты удалённого Python BACnet protocol stack.
- `tests/test_dev196_bacnet_fbd_fan_publish.py` — прежний FBD demo, который публиковал значения через удалённый Python adapter.
- Import, BACnet command registration, BACnet factory и builder methods из `avic_core/drivers/manager.py`.
- Удалены соответствующие generated `build/lib/avic_core/network` копии; `build/lib/avic_core/network/__init__.py` и `build/lib/avic_core/ui/app.py` синхронизированы с source без Python BACnet runtime.

## Fail-closed запреты

- `DriverManagerService._factories` больше не содержит `bacnet-ip`.
- `register_adapter_factory("bacnet-ip", ...)` отклоняется с ошибкой: BACnet/IP runtime owned by Rust Host Control.
- `catalog()` показывает `runtime_start_supported=false` и `c_engine_available=false` в Python DriverManager.
- UI discovery, inspection, point refresh и direct re-inspection/import routes возвращают HTTP 503 с объяснением, что BACnet field I/O доступен только после Rust Host Control / C Worker / Station Runtime integration. Они не создают UDP socket и не меняют Point Runtime.
- Попытка `start_instance()` для BACnet/IP завершается отсутствующей Python factory до создания Worker/process.
- Общие DriverManager regression tests проверяют запрет регистрации BACnet factory и отсутствие Python start path.
- BACnet/IP inventory/configuration остаётся доступен для инженерной части; это не разрешает Python field I/O.

## Что оставлено

- BACnet/IP C Worker, его протокольная реализация и native tests.
- Rust Worker Registry, Host Control Register/Start/Stop и Rust Supervisor lifecycle integration test.
- `tools/bacnet_c_worker_*.py` остаются только CI acceptance harness для negative IPC/simulator tests. Workflow помечает Python как CI-only; эти скрипты не являются production BACnet runtime и не вызываются DriverManager.
- Общий Python DriverManager остаётся для других legacy/migration drivers; BACnet/IP из него исключён.
- Конфигурационные BACnet DTO в `network/contracts.py` оставлены как side-effect-free schema/data validation; они не открывают сокеты и не исполняют протокол.

## Архитектурная сверка

- Python Core остаётся engineering/configuration/compiler plane, но не BACnet protocol runtime.
- Rust Supervisor — единственный владелец BACnet C Worker lifecycle.
- C Worker остаётся bounded protocol process; Supervisor не становится telemetry proxy.
- Rust Station Runtime должен стать единственным владельцем BACnet point/value/quality/alarm/history path после Data Plane integration.
- Нельзя восстанавливать Python fallback и нельзя запускать два runtime owner для одного DriverInstance.
- Текущий cutover намеренно не утверждает готовность telemetry: BACnet C Worker ещё не подключён к authenticated Data Plane и trusted Station Runtime ingress.

## Проверки

- Статически проверено дерево GitHub: удалённые adapter, Python BACnet client/property reader/Trend integration и legacy test modules отсутствуют.
- Проверены исходники DriverManager и UI: отсутствуют BACnet adapter import, registration command, builder/factory и direct Python BACnet socket paths; BACnet factory registration fail-closed; discovery/inspect/read-values/import endpoints fail-closed.
- Добавлены regression tests: Python DriverManager не может стартовать BACnet/IP; UI discovery, inspection и point refresh возвращают HTTP 503 без вызова Python BACnet socket client.
- Workflow BACnet CI теперь запускается при изменении DriverManager и соответствующих tests; Python step назван CI-only acceptance harness.
- Текущий exact HEAD до обновления этого журнала: `1fe29f350e997fc8a28e02fa15cfcfdc07f289da`; финальная синхронизация UI/build-копий и тестов выполняется в последующих коммитах этой же ветки. GitHub Actions run для последнего HEAD пока не найден; Linux/Windows CI не подтверждён.
- Cargo/Pytest/CMake в этой сессии локально не запускались. Никакой успешный test run не заявляется.

## Статус

- SPECIFIED: BACnet/IP runtime ownership belongs to Rust Host Control / Supervisor.
- IMPLEMENTED: Python adapter, factory, launch/read/poll/publish path and legacy tests removed; DriverManager blocks BACnet Python runtime.
- TESTED: pending exact-head CI.
- ACCEPTED: pending exact-head CI and later BACnet Data Plane → Rust Station Runtime acceptance.
