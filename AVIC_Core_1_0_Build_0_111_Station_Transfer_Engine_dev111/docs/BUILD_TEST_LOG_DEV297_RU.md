# AVIC Core — журнал DEV297
Дата: 29.11.2026
Ветка: `runtime/rust-supervisor-dev295`
Коммиты: `c6a375c854878dd784dbb915097e1c9da8eb1efb`, `3ab30ed14ccf1cd9a6bdf6c715764bfe99b07afa`
Статус: IPC pipe transport implementation added; CI and live integration tests pending.

## Реализовано
- Rust Supervisor теперь забирает stdin/stdout/stderr из Child, а не оставляет неуправляемые pipe handles.
- stdin доступен через `send_frame`: запись кадра AVIC IPC v1 с тем же 4-byte big-endian prefix и UTF-8 JSON body.
- stdout обслуживается отдельным reader thread: кадры декодируются общим bounded frame codec и поступают в ограниченную очередь ёмкостью 128 сообщений.
- stderr постоянно вычитывается отдельным потоком, чтобы диагностический вывод C Worker не блокировал процесс.
- Добавлены API `receive_frame(id, timeout)` и `send_frame(id, body)`; таймаут получения не блокирует вызывающий поток.
- При остановке worker IPC receiver закрывается, чтобы поток чтения не оставался навсегда заблокированным на заполненной очереди.
- При перезапуске создаются новые pipe handles и новая IPC очередь.

## Границы ответственности
- Rust отвечает за владение процессом, транспорт и ограничение очереди.
- Python Core по-прежнему должен проверять полную envelope schema, scope, worker_id, generation, sequence, correlation_id, RBAC/licensing и допуск в Point Runtime.
- Драйверы C продолжают реализовывать протоколы и не получают права записи в полевые устройства через этот транспорт.

## Что обязательно проверить
- cargo fmt --check, cargo test --all-targets, cargo clippy --all-targets -- -D warnings на Linux и Windows.
- Добавить и выполнить интеграционный worker fixture: Python -> Rust -> C worker -> Rust -> Python, включая частичные чтения/записи, EOF, malformed frame, queue saturation и stderr flood.
- Проверить отмену/остановку при полной очереди и отсутствие оставшихся процессов/потоков.
- Сохранить полный C regression для Modbus, BACnet, MQTT и Python regression.

## Известные ограничения
- Локальный IPC endpoint Rust -> Python пока отсутствует: новые методы доступны только внутри Rust API.
- Очередь ограничена и применяет backpressure; end-to-end deadline и политика overflow для критических сообщений ещё не реализованы.
- Нет process-tree containment (Windows Job Objects / Unix process groups), автоматического watchdog loop и generation fencing на стороне Rust.
- stdout queue пока не является доказательством совместимости с реальными C workers: требуется end-to-end simulator test.
- DEV297 не production-ready; hardware acceptance не проводилась.
