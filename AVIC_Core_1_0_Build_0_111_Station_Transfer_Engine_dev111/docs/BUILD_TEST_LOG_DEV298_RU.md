# AVIC Core — журнал DEV298
Дата: 29.11.2026
Ветка: `runtime/rust-supervisor-dev295`
Коммит: `e4bd68eb3160117babe5e3862af2273c4361e735`
Статус: исправлена очистка частично запущенного worker; CI ещё не подтверждён.

## Реализовано
- Исправлен сценарий частичного отказа при создании pipe handles и потоков stdout/stderr.
- Если после успешного запуска процесса не удалось получить ожидаемый pipe либо создать reader/drainer thread, Supervisor теперь вызывает kill + wait и возвращает ошибку.
- Это предотвращает оставление осиротевшего native worker при неудачной инициализации IPC транспорта.
- Уже созданный stdout reader получает закрытие pipe после завершения процесса; receiver при ошибке запуска отбрасывается.

## Проверки
- Изменение внесено в Rust Supervisor `avic-system-runtime/src/lib.rs`.
- Автоматическое выполнение cargo fmt / cargo test / clippy в этой сессии не запускалось.
- Для подтверждения требуются CI Linux + Windows и C protocol regression jobs (BACnet, Modbus, MQTT).

## Ограничения
- Не добавлен тест искусственного отказа thread spawn/pipe acquisition: такие ветви трудно детерминированно вызвать без инъекции фабрики процессов/потоков.
- send_frame всё ещё использует синхронную запись в stdin без end-to-end deadline; блокировка вызывающего потока при зависшем worker остаётся открытым риском.
- stderr пока полностью дренируется в sink, без ограниченного диагностического tail buffer.
- Нет Python control endpoint и полного Python -> Rust -> C -> Rust -> Python integration test.
- Нет Windows Job Objects / Unix process groups, watchdog loop и generation fencing.
- Аппаратная приёмка не проводилась; production-ready статус не присваивается.
