# DEV443 — BACnet/IP C Worker под Rust Supervisor

Дата: 2026-12-02  
PR: #145 (Draft)  
Базовый commit: `5005c905b827ef13ba264e58df1246486cdc6be2`  
Текущий implementation commit: `8d1bb86bc3771ef79f2cc88ec97d2f0f103132e0`  
Статус: TEST SOURCE + CI GATE ADDED / EXACT-HEAD RUN PENDING

## Цель

Добавить проверку, что уже существующий BACnet/IP C Worker совместим с реальным Rust `WorkerSupervisor` по lifecycle handshake. Это первый узкий integration gate, а не заявление о полном переносе BACnet/IP в Rust.

## Изменения

- Добавлен `rust/avic-system-runtime/tests/bacnet_ip_worker_supervisor.rs`.
- Тест запускает реальный C Worker через Rust `WorkerSupervisor`, с проверкой абсолютного executable path и SHA-256.
- Проверяется READY identity: `driver_id=bacnet-ip`, package version, IPC contract и точный набор capabilities.
- Rust Supervisor отправляет trusted BACnet/IP configure и start; тест ожидает состояние RUNNING.
- Stop проходит через существующий STOP v1: exact correlated ACK, закрытие stdin, drain EOF и bounded OS process reap.
- В BACnet/IP CI добавлены Rust toolchain и запуск этого integration test после native CMake build на Linux и Windows.
- Для Windows добавлен UCRT64 runtime path, чтобы тестируемый C Worker мог загрузить native runtime DLL.

## Подтверждённые факты исходников

- C Worker уже реализует Supervisor READY handshake, heartbeat и строгий STOP v1.
- Legacy `shutdown` отклоняется с `STOP_ACK_REQUIRED`.
- Rust `WorkerSupervisor::stop()` выбирает STOP v1 для Worker с `initial_config`.
- Поэтому DEV443 проверяет интеграцию существующих контрактов, а не добавляет второй lifecycle протокол.

## Результаты

- Изменения закоммичены в ветку `work/bacnet-ip-rust-runtime-dev442`.
- PR #145 создан как Draft поверх PR #124.
- Static review исходников и связности теста выполнен.
- GitHub Actions runs для exact HEAD `8d1bb86bc3771ef79f2cc88ec97d2f0f103132e0` на момент записи не обнаружены; тесты НЕ объявляются пройденными.
- Локальная сборка C/Rust в этой сессии не выполнялась.

## Что этот этап НЕ закрывает

- Production Worker Registry profile и dynamic DriverInstance start/stop через Rust Host Control пока не подключены; `StartDriverInstance` в Host Control намеренно fail-closed.
- BACnet C Worker пока не линкует общий C Worker Data Plane SDK.
- BACnet values/discovery пока не идут через authenticated UDS/Windows Named Pipe в Rust Station Runtime.
- Python adapter всё ещё владеет старым subprocess path и публикует в Python Point Runtime; его нельзя удалять до end-to-end замены.
- COV, segmentation, BBMD/Foreign Device, hardware acceptance и soak остаются отдельными воротами.

## Статус

- SPECIFIED: целевой Rust ownership и Data Plane migration описаны в `architecture/BACNET_IP_RUST_RUNTIME_GAP_AUDIT_DEV442_RU.md`.
- IMPLEMENTED: Rust Supervisor lifecycle integration test + Linux/Windows CI invocation.
- TESTED: pending exact-HEAD CI.
- ACCEPTED: no; lifecycle slice only.
