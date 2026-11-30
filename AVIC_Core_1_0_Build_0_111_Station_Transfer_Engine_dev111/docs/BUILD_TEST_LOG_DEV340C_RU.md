# DEV340-C — журнал разработки Host Control dispatch

## Изменения
- Добавлена диспетчеризация read-only операций ping/list_workers/worker_status.
- Добавлен ограниченный ответный envelope с request_id, contract/version, ok/result или ok/error.
- Исключены PID, пути executable и OS handles из публичного inventory.
- Внутренние ошибки Supervisor не раскрываются вызывающей стороне.
- Добавлены пределы ответа: 64 KiB и 128 Workers на inventory; большие ответы отклоняются структурированной ошибкой.
- C Worker IPC v1 не изменён.

## Тесты
- Добавлены Rust unit tests для ping, пустого inventory, correlation и безопасной ошибки неизвестного Worker.
- CI DEV340-C: ожидает запуска/завершения GitHub Actions; результаты будут внесены после фактического завершения.
- Локальные тесты не выполнялись.

## Ограничения
- Это библиотечная диспетчеризация, не сервер.
- Нет UDS/Named Pipe, peer ACL, daemon/service, Python client или ownership migration.
- Существующая Python process ownership остаётся без изменений.

## Статус
DEV340-C implementation candidate. Не production-ready до CI, transport security, platform integration и fault/recovery acceptance.
