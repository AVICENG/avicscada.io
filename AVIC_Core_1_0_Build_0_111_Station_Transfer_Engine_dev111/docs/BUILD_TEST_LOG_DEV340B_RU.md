# DEV340-B — журнал разработки Host Control API v1

## Изменения
- Добавлен отдельный строгий контракт avic.runtime.host v1; C Worker IPC v1 не изменён.
- В начальной версии разрешены только read-only ping, list_workers, worker_status.
- Добавлен ограниченный парсер 64 KiB с отказом при неизвестных полях/операциях.
- Добавлен WorkerSupervisor::list_statuses() для стабильного снимка inventory.

## Проверки
- Добавлены Rust unit tests для допустимых операций, неверной версии, неизвестных полей, payload smuggling, неизвестных операций, неверного request ID и превышения размера.
- Результаты CI будут зафиксированы после запуска GitHub Actions для этой ветки.
- Локальное выполнение тестов не заявляется.

## Ограничения
- Это контракт и библиотечный inventory API, не host daemon.
- Нет локального endpoint, ACL/peer authentication, Python client или запуска/остановки Worker через host.
- Process ownership остаётся в Python NativeDriverWorker.

## Статус
DEV340-B foundation. Не production-ready; процессная миграция не начата.
