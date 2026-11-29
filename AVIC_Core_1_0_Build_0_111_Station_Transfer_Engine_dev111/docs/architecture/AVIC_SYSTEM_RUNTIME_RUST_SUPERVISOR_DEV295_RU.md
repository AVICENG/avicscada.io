# AVIC System Runtime — Rust Supervisor DEV295

Статус: первый инфраструктурный MVP; не production acceptance.

## Границы ответственности

Rust System Runtime управляет жизненным циклом внешних процессов и не содержит реализаций полевых протоколов. BACnet, Modbus, MQTT, OPC UA и S7 остаются в C workers. KNX остаётся на согласованном отдельном драйверном пути. Python AVIC Core сохраняет объектную модель, лицензирование, RBAC, аудит, конфигурацию и authoritative Point Runtime.

DEV295 не переносит протоколы в Rust и не разрешает worker самостоятельно публиковать значения в Point Runtime.

## Реализовано

- Отдельный crate `rust/avic-system-runtime`, без сетевых/протокольных зависимостей.
- Запуск worker только по абсолютному пути к существующему executable; запуск без shell.
- Изолированные stdin/stdout/stderr pipes.
- Контроль PID и состояния процесса.
- Остановка и reap дочернего процесса.
- Контролируемый restart после exit с ограничением числа попыток и экспоненциальным backoff.
- Ограничение параметров restart policy.
- Unit tests с отдельными дочерними процессами test harness: start/stop, exit/restart, исчерпание лимита, дублирование ID, небезопасный относительный путь.

## Следующие обязательные шаги

1. Протянуть реальный C Worker через Rust supervisor и проверить IPC handshake/sequence/scope без изменения wire protocol.
2. Реализовать drain stdout/stderr, bounded IPC queues, таймауты и fail-closed поведение при переполнении.
3. Добавить Windows Job Objects и Unix process groups для завершения всего дерева процессов.
4. Подключить Rust supervisor к Python DriverManager через стабильный локальный transport; не создавать второй источник правды.
5. Добавить fault injection: kill worker, зависание, EOF, повреждённый кадр, stale generation, быстрый crash loop.
6. Провести C worker tests на Linux/Windows и ASan/UBSan/LSan; hardware acceptance отдельно.

## Ограничения

- Пока нет реального C Worker handshake в Rust.
- Пока нет полноценного контроля дочерних процессов (grandchildren).
- Pipes создаются, но чтение/дренирование и IPC multiplexing ещё не реализованы; длительный вывод worker может заполнить pipe. Поэтому этот MVP нельзя включать как production launcher для активных C workers до завершения следующего этапа.
- Перезапуск пока выполняется явным вызовом `restart_if_exited`, а не автоматическим фоновым циклом.
- Нет jitter, circuit breaker, Windows Job Objects, Unix process groups и метрик.
