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
- `tests/test_bacnet_c_worker_adapter_dev281.py` — тесты удалённой реализации.
- `tests/test_bacnet_c_worker_manager_dev281.py` — тесты регистрации/создания удалённой Python фабрики.
- Import, BACnet command registration, BACnet factory и builder methods из `avic_core/drivers/manager.py`.
- Удаление generated `build/lib` копии не потребовалось: такой adapter file в текущем дереве не найден.

## Fail-closed запреты

- `DriverManagerService._factories` больше не содержит `bacnet-ip`.
- `register_adapter_factory("bacnet-ip", ...)` отклоняется с ошибкой: BACnet/IP runtime owned by Rust Host Control.
- `catalog()` показывает `runtime_start_supported=false` и `c_engine_available=false` в Python DriverManager.
- Попытка `start_instance()` для BACnet/IP завершается отсутствующей Python factory до создания Worker/process.
- Общие DriverManager regression tests проверяют запрет регистрации BACnet factory и отсутствие Python start path.
- BACnet/IP inventory/configuration остаётся доступен для инженерной части; это не разрешает Python field I/O.

## Что оставлено

- BACnet/IP C Worker, его протокольная реализация и native tests.
- Rust Worker Registry, Host Control Register/Start/Stop и Rust Supervisor lifecycle integration test.
- `tools/bacnet_c_worker_*.py` остаются только CI acceptance harness для negative IPC/simulator tests. Workflow помечает Python как CI-only; эти скрипты не являются production BACnet runtime и не вызываются DriverManager.
- Общий Python DriverManager остаётся для других legacy/migration drivers; BACnet/IP из него исключён.

## Архитектурная сверка

- Python Core остаётся engineering/configuration/compiler plane, но не BACnet protocol runtime.
- Rust Supervisor — единственный владелец BACnet C Worker lifecycle.
- C Worker остаётся bounded protocol process; Supervisor не становится telemetry proxy.
- Rust Station Runtime должен стать единственным владельцем BACnet point/value/quality/alarm/history path после Data Plane integration.
- Нельзя восстанавливать Python fallback и нельзя запускать два runtime owner для одного DriverInstance.
- Текущий cutover намеренно не утверждает готовность telemetry: BACnet C Worker ещё не подключён к authenticated Data Plane и trusted Station Runtime ingress.

## Проверки

- Статически проверено дерево GitHub: удалённые adapter и два legacy test module отсутствуют.
- Проверены исходники DriverManager: отсутствуют BACnet adapter import, registration command и builder/factory; BACnet factory registration fail-closed.
- Добавлен regression test: Python DriverManager не может стартовать BACnet/IP и сообщает runtime_start_supported=false.
- Workflow BACnet CI теперь запускается при изменении DriverManager и соответствующих tests; Python step назван CI-only acceptance harness.
- Exact-head Linux/Windows GitHub Actions для последнего commit пока не подтверждён.
- Cargo/Pytest/CMake в этой сессии локально не запускались. Никакой успешный test run не заявляется.

## Статус

- SPECIFIED: BACnet/IP runtime ownership belongs to Rust Host Control / Supervisor.
- IMPLEMENTED: Python adapter, factory, launch/read/poll/publish path and legacy tests removed; DriverManager blocks BACnet Python runtime.
- TESTED: pending exact-head CI.
- ACCEPTED: pending exact-head CI and later BACnet Data Plane → Rust Station Runtime acceptance.
