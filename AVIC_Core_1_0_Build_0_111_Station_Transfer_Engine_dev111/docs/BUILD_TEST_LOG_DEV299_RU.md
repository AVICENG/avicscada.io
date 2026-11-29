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
