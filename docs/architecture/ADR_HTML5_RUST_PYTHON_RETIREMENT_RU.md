# ADR: HTML5 + Rust architecture and Python retirement

- Статус: PROPOSED — supersedes legacy Python ownership statements after review.
- Область: Engineering Workbench, Engineering Core, HTTP Host, Supervisor, Station Runtime, C Workers.
- Связанные решения: ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md, ADR_UNIVERSAL_DRIVER_SDK_RU.md, ARCHITECTURE_CHANGE_GATE_RU.md.

## Решение

Целевая и единственная новая архитектурная линия AVIC:

HTML/CSS/JavaScript Workbench → Rust HTTP Host / Engineering API → Rust Engineering Core / Project Store / Compiler / Deployment / Supervisor / Station Runtime → C Protocol Workers → devices.

Python не является частью целевой архитектуры. Запрещено добавлять Python в новый UI, backend, engineering services, compiler, runtime, Supervisor control path, driver host, deployment или fallback. Существующие Python-компоненты — legacy migration scope; их нельзя считать целевым источником истины или расширять новыми функциями. Удалять их следует поэтапно после переноса ответственности, тестов и подтверждения отсутствия активных зависимостей.

## Владение

- HTML/CSS/JavaScript: только presentation/client interaction. Браузер не владеет каноническими объектами, секретами, процессами Workers или runtime состоянием.
- Rust HTTP Host/API: HTTP serving, authentication/session, CSRF, RBAC enforcement, request validation и маршрутизация к Rust services.
- Rust Engineering Core: canonical object model, Project/Station Store, Driver Registry, validation/compiler, artifacts, deployment orchestration.
- Rust Supervisor: единственный владелец Worker process lifecycle, watchdog, restart, fencing и process recovery.
- Rust Station Runtime: FBD Scheduler, Point/Signal Runtime, quality, command ownership/engine и детерминированное исполнение.
- C Workers: протокольный I/O. Не владеют engineering tree, FBD, alarms, history, schedules, user permissions или deployment.

## IPC и потоки

1. Browser ↔ Rust HTTP Host: same-origin authenticated HTTP/API. Любые write routes требуют CSRF, scoped RBAC, audit и typed command APIs.
2. Rust Engineering Core/Host ↔ Rust Supervisor: внутренний versioned control contract для lifecycle, status, readiness и deployment coordination. Supervisor остаётся единственным process owner.
3. C Worker ↔ Rust Station Runtime: отдельный bounded bidirectional data/control contract. Supervisor не проксирует hot telemetry/commands.
4. Station ↔ Station: отдельный межстанционный протокол с собственной моделью identity, authorization, TTL, generation и fencing.

Не объединять эти каналы в один универсальный IPC. Конкретный транспорт/serialization выбирается по измерениям и поддержке Rust/C; Python interoperability не является требованием.

## Проекты, компиляция и deployment

Rust Project Store и Rust Compiler формируют версионированный Station Artifact с canonical FBD IR, point/device bindings, driver configuration references без секретов, dependency digests, Artifact ID и Generation. Deployment выполняет stage → validate → readiness → activate → confirm/rollback. HTML Workbench редактирует через typed Rust API и не компилирует проект локально.

## Миграция и запреты

- Не создавать новые Python imports, packages, endpoints, subprocess launchers, adapters или generated runtime code.
- Не добавлять второй владелец Worker lifecycle или command execution.
- Не оставлять Python как скрытый fallback при недоступности Rust.
- Существующие Python files могут временно присутствовать только как явно помеченный legacy до миграции; они не должны расширять production behavior.
- Удаление каждого legacy участка подтверждается dependency search, regression tests, packaging checks и доказательством, что HTML/Rust path выполняет соответствующую функцию.
- Нельзя заявлять «Python удалён», пока репозиторий, CI, installers, runtime launch paths и deployment artifacts не проверены.

## Статус

Это целевое архитектурное решение и план миграции. Оно не утверждает, что Python уже физически удалён или что Rust Core/Compiler/Supervisor/Runtime полностью завершены. Каждая зона получает SPECIFIED / IMPLEMENTED / TESTED / ACCEPTED отдельно.