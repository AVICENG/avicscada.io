# AVIC Core — журнал DEV296
Дата: 29.11.2026
Ветка: `runtime/rust-supervisor-dev295`
Коммит реализации: `bd9abd2abe352a2d7643e3278a7cd30f61170d7f`
Статус: транспортный этап реализован в исходном коде; форматирование Rust исправлено по результатам первого CI; повторная CI-проверка ожидается.

## Реализовано
- В Rust System Runtime добавлен ограниченный codec кадров AVIC Driver IPC v1.
- Формат сохранён без изменений: 4 байта unsigned big-endian длины, затем UTF-8 JSON body.
- Максимальный размер body — 1 МиБ; нулевой размер, превышение лимита, неполный заголовок/тело и некорректный UTF-8 отклоняются.
- Чтение корректно различает чистый EOF между кадрами и обрыв внутри кадра.
- Запись использует write_all и не изменяет JSON payload.
- По результатам первого CI применён rustfmt к существующему коду Supervisor; оба Rust job ранее остановились именно на cargo fmt --check до запуска тестов.
- Rust остаётся транспортным слоем: проверка полной JSON-схемы, scope, worker_id, generation, sequence, correlation_id и разрешение публикации точек остаются на стороне Python Core.

## Добавленные тесты
- round-trip с проверкой big-endian заголовка и сохранения UTF-8 JSON bytes;
- чистый EOF;
- truncated header и truncated body;
- zero length и oversized frame;
- invalid UTF-8;
- запрет пустого и не-UTF-8 payload при записи.

## Обязательные проверки перед признанием этапа пройденным
- Rust: cargo fmt --check, cargo test --all-targets, cargo clippy --all-targets -- -D warnings на Linux и Windows — повторный запуск после исправления форматирования ещё не завершён.
- C regression без исключений: Modbus, BACnet, MQTT native builds, IPC negative tests, simulators и sanitizers.
- Python regression.
- Последующий этап: реальный двунаправленный proxy C worker ↔ Rust ↔ Python с bounded queues, deadlines, generation fencing и process-tree containment.

## Ограничения
- Codec пока не подключён к stdin/stdout живого C worker.
- Rust пока не является launcher для Python DriverManager.
- Не реализованы управляющий endpoint, проксирование request/response/events, watchdog loop, backpressure, circuit breaker, Unix process groups и Windows Job Objects.
- DEV296 не является production-ready и не подтверждает hardware acceptance.
- PR #30 Modbus и PR #31 BACnet остаются отдельными открытыми draft PR; их CI и hardware acceptance не считаются пройденными.
