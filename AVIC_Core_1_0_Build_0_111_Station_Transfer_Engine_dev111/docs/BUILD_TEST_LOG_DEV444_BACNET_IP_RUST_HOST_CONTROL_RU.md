# DEV444 — BACnet/IP: DriverInstance lifecycle в Rust Host Control

Дата: 2026-12-02  
PR: #145 (Draft)  
Статус: IMPLEMENTED IN SOURCE / LEGACY PYTHON ADAPTER REMOVED / EXACT-HEAD CI PENDING

## Цель

Перевести эксплуатационное владение BACnet/IP C Worker на нормативный Rust Host Control. Python не участвует в новом lifecycle path: ни spawn, ни restart, ни stop. Trusted Worker Registry остаётся единственным источником executable, digest, arguments, capabilities и config schema.

## Изменения

### Rust Host Control

- Реализован ранее fail-closed `StartDriverInstance`.
- Добавлена строгая v2 операция `StopDriverInstance`; принимает только installation/project/station/driver_instance IDs, не принимает executable path, args, PID, hash или protocol config.
- Registration уже восстанавливает immutable `PreparedWorkerInstance` только из trusted registry profile.
- Start берёт только подготовленный `WorkerSpec` из HostInstanceTable и передаёт его единственному `WorkerSupervisor`.
- Start ждёт до 10 секунд, опрашивая Supervisor watchdog, пока Worker не подтвердит `RUNNING` после initialize/configure/start/READY. Сам факт spawn не переводит DriverInstance в ACTIVE.
- `ACTIVE` записывается в durable HostGenerationLedger только после подтверждённого RUNNING.
- Если READY не подтверждён, Supervisor выполняет bounded stop; подтверждённый reap переводит instance в STOPPED, неопределённое завершение — в QUARANTINED.
- Stop принимает только ACTIVE/QUARANTINED instance. Только результат Supervisor STOP v1 + EOF + OS process reap позволяет durable transition в STOPPED. Любая ошибка остаётся QUARANTINED.
- Добавлены parser tests для строгой схемы `stop_driver_instance`.

### End-to-end integration test

`rust/avic-system-runtime/tests/bacnet_ip_worker_supervisor.rs` теперь проверяет полный путь:

1. Создание protected registry directory.
2. Копирование BACnet C Worker в registry root, SHA-256 pin.
3. Загрузка trusted registry и BACnet/IP profile.
4. Durable DriverInstance registration.
5. Start через Host Control → Supervisor → C Worker READY.
6. Проверка ACTIVE в HostInstanceTable.
7. Stop через Host Control → STOP v1 → EOF → фактический OS reap.
8. Проверка STOPPED в HostInstanceTable.

В этом тесте нет Python adapter, Python subprocess, Python protocol stack или Python Point Runtime.

## Архитектурная сверка

- Rust Supervisor остаётся единственным владельцем C Worker lifecycle.
- Python Core не получает executable/args/hash и не управляет процессом.
- Worker Registry immutable/trusted; пользовательский Host Control request не может подменить launch metadata.
- Artifact generation остаётся отделённой от Supervisor runtime generation.
- ACTIVE/STOPPED подтверждаются только после фактического lifecycle evidence и durable ledger commit.
- Failure to prove process exit сохраняет QUARANTINED, не освобождая ownership по предположению.
- Control Plane и Data Plane остаются разделены: этот этап переносит только lifecycle control; telemetry пока не считается перенесённой.

## Результаты и ограничения

- Изменены Rust Host Control parser/dispatcher и BACnet integration test.
- Источник изменён в ветке `work/bacnet-ip-rust-runtime-dev442`.
- Последний exact HEAD после DEV445: `0517da23b65419d1701f895f64ca0804d0b9019f`. GitHub Actions run для этого SHA пока не найден; Linux/Windows CI не подтверждён.
- Локальные cargo test / fmt / clippy в этой сессии не запускались.
- DEV445: удалён `avic_core/drivers/bacnet_c_worker_adapter.py`, два adapter/manager legacy test modules и Python BACnet adapter registration/build path из `DriverManagerService`; generated `build/lib` copy в текущем дереве отсутствовала.
- `register_adapter_factory("bacnet-ip", ...)` теперь fail-closed с явной ошибкой `Rust Host Control`; BACnet/IP отсутствует среди Python DriverManager runtime factories.
- BACnet/IP inventory/catalog остаётся доступен, но `runtime_start_supported=false` в Python DriverManager до UI/Deployment cutover на Rust Host Control. Python не должен запускать BACnet C Worker.
- Старые Python adapter tests удалены как тесты удалённой реализации; в общих DriverManager tests добавлена проверка запрета Python BACnet factory.
- Подробный журнал удаления и fail-closed проверки: `docs/BUILD_TEST_LOG_DEV445_BACNET_PYTHON_ADAPTER_REMOVAL_RU.md`.
- Python scripts под `tools/` остаются только build/CI acceptance harness для запуска C Worker в тестах; они не являются полевым BACnet runtime и не должны импортироваться/вызываться из production DriverManager.

## Статус

- SPECIFIED: Rust-only lifecycle ownership.
- IMPLEMENTED: durable Host Control Register/Start/Stop path + C Worker integration test source.
- TESTED: pending exact-HEAD Linux/Windows CI.
- ACCEPTED: pending exact-HEAD CI and Runtime Data Plane integration.
