# DEV322 — неблокирующая входящая IPC-очередь Supervisor

Дата: 29.11.2026  
Ветка: `runtime/supervisor-inbound-overflow-dev322`  
PR: #37

## Цель

Устранить блокировку stdout reader при заполнении bounded inbound IPC queue. Медленный потребитель в Python Core не должен блокировать поток чтения Worker и создавать неограниченный/непредсказуемый каскад блокировок.

## Изменения

- Заменена блокирующая доставка входящих кадров через `SyncSender::send` на неблокирующую `try_send`.
- При заполнении очереди устанавливается отдельный атомарный fault-флаг входящего IPC.
- После overflow stdout reader прекращает доставку новых кадров; повторное возобновление доставки для этой IPC-сессии запрещено.
- На следующем вызове `status()` или `receive_frame()` Supervisor завершает containment tree только затронутого Worker, ожидает завершения процесса, закрывает принадлежащие ему I/O каналы/потоки и переводит lifecycle в `EXITED`.
- При overflow `receive_frame()` возвращает явную ошибку, а не маскирует потерю данных как обычный timeout.
- Добавлен unit regression test: очередь заполнена, второй кадр не блокирует доставку, fault фиксируется, последующие кадры отклоняются.

## Проверки

- Изменение записано в commit `fac7111e6d35b30ce8e4a07bb84d0adc2c3d93e5`.
- PR #37 открыт как Draft.
- GitHub Actions Rust Supervisor CI run #32 / ID `46285258053` завершился **success** на Linux и Windows.
- Linux: `cargo fmt -- --check` PASS; `cargo test --all-targets` — **22 passed, 0 failed, 2 ignored**; Clippy PASS.
- Windows 2025: `cargo fmt -- --check` PASS; `cargo test --all-targets` — **25 passed, 0 failed, 2 ignored**; Clippy PASS.
- Новый regression test `inbound_queue_overflow_is_nonblocking_and_marks_worker_fault` прошёл на обеих платформах.
- Полная AVIC Core Python/C CI run #32 / ID `46285258050` на момент обновления ещё pending; её результат не подменяется результатом Rust CI.
- Локальный cargo запуск из этой сессии не выполнялся; использованы именно GitHub Actions результаты.

## Ограничения и следующие шаги

- Это реактивная изоляция: overflow обрабатывается при следующем вызове API Supervisor. Постоянный background watchdog/control loop ещё требуется.
- Не реализованы здесь READY challenge/response, строгая проверка JSON envelope, корреляция запросов, durable supervisor epoch/generation, локальный Core Control API и полноценный scheduler restart.
- Тест проверяет неблокирующую семантику bounded queue; сквозной flood/crash/recovery test с реальным Worker остаётся обязательным.
- Python launcher не удаляется.
- Статус Supervisor остаётся **не зелёный** до прохождения полной S1–S4 и end-to-end acceptance.

## Решение по приёмке

DEV322 закрывает один конкретный риск S2 (inbound backpressure), но сам по себе не меняет общий readiness level.