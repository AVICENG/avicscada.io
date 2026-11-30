# DEV340-B — локальный Host Control API v1 (начальный контракт)

## Назначение

Отделить управление AVIC Runtime Host от существующего avic.driver.ipc v1, которым обмениваются Rust Supervisor и C Workers. Эти протоколы не взаимозаменяемы.

## Что добавлено

- Строгий парсер avic.runtime.host v1.
- Ограничение тела запроса 64 KiB.
- Обязательные поля contract, version, request_id, operation, payload; неизвестные поля отклоняются.
- Начальный read-only набор: ping, list_workers, worker_status.
- Валидация request ID и worker ID.
- Snapshot inventory через WorkerSupervisor::list_statuses() в стабильном порядке.

## Почему пока нет StartWorker/StopWorker

Нельзя принимать от Python произвольный executable path, аргументы процесса или shell-команду. До включения мутаций должны быть готовы доверенный каталог драйверов (approved package, executable hash, version, capabilities), client identity/peer ACL и установка endpoint с платформенной защитой. В v1 неизвестные операции закрыты по умолчанию.

## Что не реализовано

- Нет named pipe / Unix domain socket listener.
- Нет Windows DACL и проверки peer identity.
- Нет host daemon/service или service manager integration.
- Нет StartWorker/StopWorker/SendRequest и Python client.
- Нет persistent desired-state inventory или Core reattach/reconciliation.
- Никакой C Worker ownership не переносится этим изменением.

## Приёмка

- Strict parser tests: valid operations, unknown fields, wrong version, unknown operations, payload smuggling, invalid IDs, oversized frame.
- Полный Rust Linux/Windows CI и AVIC Core CI обязательны.
