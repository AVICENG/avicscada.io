# AVIC Core — журнал DEV299
Дата: 29.11.2026
Ветка: `runtime/rust-supervisor-dev295`
Коммит: `2edceb9f1b8f2d9102ea165e8ab5b4d0f33c18d0`
Статус: добавлен bounded stderr diagnostic tail; CI не подтверждён.

## Реализовано
- Rust Supervisor больше не выбрасывает весь stderr native worker в sink.
- stderr по-прежнему вычитывается отдельным потоком, чтобы процесс не блокировался при большом диагностическом выводе.
- Последние 16 KiB stderr сохраняются в кольцевом буфере на worker.
- Добавлен API `stderr_tail(id)` для получения диагностического хвоста.
- Буфер очищается при перезапуске worker, поэтому диагностика разных поколений процесса не смешивается.
- Буфер ограничен по памяти; старые байты удаляются по мере поступления новых.

## Проверки
- Изменение записано в `rust/avic-system-runtime/src/lib.rs`.
- cargo fmt, cargo test и clippy в этой сессии не запускались.
- Требуется CI на Linux и Windows, а также интеграционный тест stderr flood и проверка корректности tail при UTF-8 границах.

## Ограничения
- API возвращает lossy UTF-8 представление: при разрезанной границе многобайтного символа некорректный байт заменяется символом замены, что приемлемо для диагностики, но не для машинных данных.
- `send_frame` пока не имеет независимого end-to-end deadline и может блокировать вызывающий поток.
- Python Core пока напрямую владеет C worker через текущий NativeDriverWorker; Rust process ownership ещё не подключён к локальному Python control endpoint.
- Нет process-tree containment (Windows Job Objects / Unix process groups), watchdog loop и generation fencing.
- Аппаратная приёмка не проводилась; production-ready статус не присваивается.


## DEV303 — Rust CI formatting regression

- По PR #32 изучен CI run `46247423636`. Python regression, C Worker build/protocol jobs (BACnet Linux, Modbus Linux/Windows, MQTT Linux/Windows), BACnet sanitizer jobs, OPC UA native probe jobs и S7 C-only policy jobs завершились успешно.
- Оба Rust System Runtime jobs (Ubuntu и Windows) остановились на шаге `cargo fmt --check`; cargo test и Clippy были пропущены вследствие раннего форматирующего отказа. Это не ошибка компиляции/тестов, поскольку эти шаги не запускались.
- По rustfmt diff исправлено форматирование `rust/avic-system-runtime/src/lib.rs`: multiline error construction, process spawn signature, pipe error branches, stdout reader closure, send/receive/stderr accessors и assertions.
- Исправление зафиксировано коммитом `c174120a19e789c2baf2d33ac5aea3281c132a2d`.
- Новый CI для этого коммита ещё не появился в GitHub Actions; rustfmt/cargo test локально не запускались в этой среде. Не объявлять Rust CI исправленным до повторного workflow.
- Архитектурные пробелы не закрыты: локальный Python control endpoint отсутствует, Python всё ещё сам запускает C Worker, end-to-end write deadline отсутствует, Windows Job Object/Linux process-group containment отсутствует, watchdog/generation fencing отсутствуют.


## DEV304 — точечное исправление rustfmt

- Повторно изучен CI run `46253151658` для PR #32: Linux и Windows Rust jobs оба завершились на `cargo fmt --check`; тесты и Clippy были пропущены.
- Фактический rustfmt diff указывал на единственный оставшийся участок в `receive_frame()`: цепочка `self.workers.get_mut(id)` должна быть разнесена на несколько строк.
- Исправление внесено в `rust/avic-system-runtime/src/lib.rs`, commit `d3a2c5c19e42eb5419a05b1ac2e37c4b69966abc`.
- На момент записи повторный CI для DEV304 ещё не подтверждён. Не считать rustfmt, cargo test или Clippy пройденными до завершения нового workflow.
- Это только исправление форматирования; блокировки `send_frame`, отсутствие Python↔Rust endpoint, process-tree containment, watchdog и generation fencing остаются открытыми.
