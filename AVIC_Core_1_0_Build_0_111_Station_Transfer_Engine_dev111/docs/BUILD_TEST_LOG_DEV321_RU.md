# DEV321 — независимость жизненного цикла C Workers

Дата: 29.11.2026  
Ветка: `runtime/rust-supervisor-dev295`

## Цель

Проверить базовое требование AVIC: каждый протокольный C Worker имеет отдельный процесс и независимый жизненный цикл. Остановка или самостоятельное завершение одного Worker не должны останавливать соседние Worker.

## Изменения

- Добавлен Rust regression test `workers_have_independent_lifecycles_and_failures`.
- Тест запускает три независимых процесса на одном Supervisor.
- Первый Worker штатно останавливается; второй обязан остаться RUNNING.
- Третий Worker самостоятельно завершается; второй обязан продолжить работу.
- Проверяется сохранение реестра Worker и независимое завершение второго процесса.
- Протокольная логика BACnet/Modbus/MQTT не затрагивалась.

## Проверки

- Изменение внесено в Rust Supervisor crate.
- GitHub Actions для нового commit обязателен: Linux + Windows, `cargo fmt --check`, `cargo test --all-targets`, `cargo clippy --all-targets -- -D warnings`.
- Полная AVIC Core Python/C regression matrix также обязательна.
- На момент записи журнала CI для commit ещё не подтверждён. Успешное прохождение теста не заявляется.

## Ограничения

Этот тест проверяет независимость управления процессами, но не доказывает:
- end-to-end передачу C Worker IPC через Rust в Python Core;
- authenticated READY handshake;
- durable fencing после перезапуска Supervisor;
- полную миграцию DriverManager с Python subprocess на Rust;
- hardware acceptance BACnet/Modbus;
- промышленную готовность связки.

Удаление Python `NativeDriverWorker` запрещено до завершения миграции и полной acceptance-матрицы.
