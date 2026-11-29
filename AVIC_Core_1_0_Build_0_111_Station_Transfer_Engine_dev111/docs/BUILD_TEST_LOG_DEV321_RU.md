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

- GitHub Actions Rust Supervisor CI run #31 / ID `46283740095` на commit `e91e2b66bcb5d81cb70e26c07cd92d788e532ae9` завершился **success** на Linux и Windows.
- Linux: `cargo fmt --check` PASS; `cargo test --all-targets` — **21 passed, 0 failed, 2 ignored**; Clippy PASS.
- Windows 2025: `cargo fmt --check` PASS; `cargo test --all-targets` — **24 passed, 0 failed, 2 ignored**; Clippy PASS.
- Полная AVIC Core Python/C regression matrix run #1300 / ID `46283740127` запущена отдельно и на момент обновления журнала ещё ожидает выполнения. Её результат не переносится из Rust CI.

## Ограничения

Этот тест проверяет независимость управления процессами, но не доказывает:
- end-to-end передачу C Worker IPC через Rust в Python Core;
- authenticated READY handshake;
- durable fencing после перезапуска Supervisor;
- полную миграцию DriverManager с Python subprocess на Rust;
- hardware acceptance BACnet/Modbus;
- промышленную готовность связки.

Удаление Python `NativeDriverWorker` запрещено до завершения миграции и полной acceptance-матрицы.
