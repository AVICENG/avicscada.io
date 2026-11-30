# DEV340-C — диспетчеризация Host Control API v1

## Цель этапа

Добавить безопасную обработку уже валидированных read-only запросов внутри Rust Runtime Supervisor. Это следующий слой после строгого парсера DEV340-B, но ещё не транспорт и не служба.

## Реализовано

- `HostControlRequest::dispatch` обрабатывает только операции, прошедшие строгий парсер DEV340-B.
- `ping` возвращает идентификатор сервиса и версию контракта.
- `list_workers` получает inventory через единственного владельца `WorkerSupervisor::list_statuses()`.
- `worker_status` читает состояние одного зарегистрированного Worker.
- Ответы содержат исходный `request_id`, контракт и версию.
- Ошибки возвращаются структурированными кодами `worker_not_found` и `supervisor_error`; внутренние детали Supervisor наружу не выдаются.
- Inventory не раскрывает PID, executable path, аргументы запуска, pipe handles или OS handles.
- Ответ ограничен 64 KiB; список inventory отклоняется при количестве более 128 Workers, чтобы не создавать неограниченный ответ.
- Wire contract `avic.driver.ipc` v1 не менялся.

## Ответ Worker

Публичная проекция статуса ограничена полями: `worker_id`, `state`, `restart_count`, `last_exit_code`, `last_signal_termination`. Она намеренно не содержит PID и сведения о запуске процесса.

## Проверки

Добавлены unit tests для:
- корреляции ping response по request ID;
- пустого inventory;
- структурированной ошибки неизвестного Worker;
- отсутствия PID/executable в ответе.

GitHub Actions для DEV340-C должны подтвердить сборку и тесты на Linux и Windows. Локальное выполнение не заявляется.

## Не реализовано / ограничения

- Нет UDS listener или Windows Named Pipe listener.
- Нет peer authentication, Unix socket permissions или Windows DACL.
- Нет host daemon/service и service-manager integration.
- Нет Python client, reconnect/reattach или desired-state reconciliation.
- Нет StartWorker/StopWorker/SendRequest.
- Python по-прежнему владеет C Worker process lifecycle.

## Архитектурная граница

Dispatch должен выполняться в контексте одного владельца Supervisor. Нельзя одновременно вызывать его методы из нескольких connection threads. Будущий transport layer должен передавать запросы в один bounded command queue/event loop; он не должен создавать отдельный Supervisor на каждое соединение.

## Статус

DEV340-C — read-only dispatch foundation. Не является локальным IPC endpoint и не завершает миграцию DriverManager.
