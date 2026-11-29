# DEV295 — Rust System Runtime Supervisor MVP

Дата: 29.11.2026  
Ветка: `runtime/rust-supervisor-dev295`  
Статус: реализация первого MVP; CI ожидается; production readiness не подтверждена.

## Назначение

Добавлен отдельный Rust System Runtime для управления жизненным циклом внешних native worker процессов. Rust не реализует сетевые протоколы и не заменяет C workers.

## Реализовано

- Новый crate `rust/avic-system-runtime` без протокольных зависимостей.
- Запуск worker только по абсолютному пути к существующему executable; `shell=false` по модели std::process::Command.
- Изоляция stdin/stdout/stderr через pipes.
- Контроль PID, состояния и завершения дочернего процесса.
- Явная остановка с завершением и reap процесса.
- Ручной контролируемый restart после завершения процесса.
- Экспоненциальный backoff с верхним пределом и ограничением числа restart.
- Проверка идентификатора worker, executable и границ restart policy.
- Rust unit tests: запуск/остановка, обнаружение exit, restart, исчерпание лимита, duplicate ID и небезопасный относительный executable.
- Добавлен отдельный CI job для Linux и Windows: rustfmt, cargo test, Clippy с `-D warnings`.

## C-регрессия — обязательная часть DEV295

Существующие C jobs не удалялись и не заменялись Rust тестами. Этот PR сохраняет полные независимые проверки C worker:

- Modbus C Worker: Linux build + IPC/protocol tests.
- Modbus C Worker: ASan/UBSan/LeakSanitizer.
- Modbus C Worker: Windows UCRT64 build + IPC/Modbus tests.
- BACnet C Worker: Linux/Windows build + CTest codec tests.
- BACnet C Worker: IPC lifecycle и fail-closed negative acceptance.
- BACnet C Worker: upstream BACnet/IP simulator integration.
- BACnet C Worker: ASan/UBSan/LeakSanitizer и IPC negative tests.
- MQTT Paho C probe/worker: native builds и Mosquitto acceptance на Linux/Windows.

Rust CI не считается заменой C acceptance. C тесты должны оставаться зелёными на каждом последующем этапе.

## Что проверено фактически

- Изменения записаны в Git ветку и PR.
- Локальная компиляция Rust/C в этой сессии не выполнялась.
- GitHub Actions должен подтвердить Rust Linux/Windows, Python regression и существующие C jobs.
- До успешного CI ни один результат не объявляется пройденным.

## Ограничения MVP

- Rust пока не подключён как launcher в Python DriverManager.
- Не реализовано дренирование stdout/stderr; при длительном непрочитанном выводе pipe может заполниться. Поэтому активные C workers пока нельзя переводить под этот MVP.
- Нет IPC framing/handshake proxy, bounded queues, timeout/circuit breaker.
- Нет Windows Job Objects и Unix process groups.
- Restart вызывается явно, фонового watchdog loop ещё нет.
- Нет hardware acceptance.

## Следующий этап

DEV296: подключить один реальный Modbus C Worker через Rust Supervisor, добавить потоковое чтение/дренирование stdout/stderr и IPC handshake, затем повторить тот же путь для BACnet C Worker. Сохранить C-only протоколы, read-only ограничения и независимые C simulator/sanitizer тесты.
