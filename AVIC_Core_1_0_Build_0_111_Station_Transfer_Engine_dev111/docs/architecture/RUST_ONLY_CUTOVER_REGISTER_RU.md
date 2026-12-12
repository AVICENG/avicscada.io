# AVIC — Engineering Platform Status

## Архитектура

- **Engineering Host / Core / API / Security / Station Runtime / Supervisor:** Rust.
- **Protocol I/O:** независимые C Workers под единственным управлением Rust Supervisor.
- **Engineering Workbench:** HTML5, CSS и JavaScript, работает через Rust Engineering API.
- **Контракт данных:** canonical Project/Station/Device/Point model, versioned Station Artifacts, Artifact ID и Generation.

## Обязательные границы

1. Rust Supervisor единолично владеет lifecycle C Workers.
2. Station Runtime владеет FBD Scheduler и Point/Signal Runtime.
3. Control Plane и Data Plane разделены; Worker telemetry поступает напрямую в Station Runtime.
4. Команды проходят единый Command Gateway/Engine с lease, arbitration/fencing, generation, quality и interlock.
5. ACK/NACK не подменяет физический readback.
6. Deployment использует двухфазные stage/activate операции.
7. HA использует active generation/epoch fencing и исключает двойное владение объектом.

## Состояние реализации

- HTML5 Engineering Tree: отдельный браузерный клиент, RU/EN и изменяемые панели.
- Engineering API: защищённый read-only tree API; изменения модели и полный набор инженерных операций требуют дальнейшей реализации.
- Engineering Host: существует библиотечная композиция; самостоятельный production executable и listener требуют завершения.
- Security: требуется завершить production session provider, bootstrap, RBAC, CSRF, MFA/recovery и audit integration.
- Station Runtime/Supervisor: отдельные Rust crates и C Worker contracts существуют; требуется сквозное acceptance на Windows/Linux.
- Driver Manager, FBD/Wiresheet, Graphics, Alarms, History и Schedules: развивать как единые рабочие представления Workbench через Rust API.

## Следующие этапы

1. Завершить исполняемый Rust Engineering Host и безопасный bootstrap.
2. Подключить HTML5 Workbench к Host, session lifecycle и авторизации.
3. Реализовать транзакционные инженерные операции Project/Station/Network/Driver/Device/Point.
4. Завершить Supervisor lifecycle, Data Plane и Command Gateway end-to-end.
5. Завершить FBD, Graphics, Alarm/Event, History и Scheduler workflows.
6. Подтвердить чистую сборку, запуск и acceptance на Windows и Linux.

## Правило готовности

Функция считается готовой только при наличии реализации, native tests, отрицательных сценариев, проверки отказов и подтверждённого end-to-end пути. Наличие crate, файла, API route или UI элемента само по себе не является подтверждением готовности.
