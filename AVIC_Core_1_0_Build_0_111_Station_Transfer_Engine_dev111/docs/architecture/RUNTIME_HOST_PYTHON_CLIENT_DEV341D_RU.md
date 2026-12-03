# DEV341-D — Python Core client для Host Control v1/v2

## Архитектурная граница

Python-клиенты являются Control Plane API для связи инженерного Core с отдельным AVIC Runtime Host. Они не запускают Host/Worker процессы, не владеют COM/TTY/RS-485, не выполняют протокольный I/O и не переносят Worker telemetry Data Plane.

Доступны два транспорта:
- Linux: AF_UNIX / UDS;
- Windows: локальный Named Pipe с проверкой клиентской SID на стороне Host.

Одна команда на одно соединение; 4-byte big-endian length + UTF-8 JSON; frame limit 64 KiB; абсолютный deadline; строгая корреляция request_id; ошибки транспорта, протокола и Host разделяются.

## Реализованные методы клиента

Host Control v1:
- ping();
- list_workers();
- worker_status(worker_id).

Host Control v2:
- start_worker(worker_id) / stop_worker(worker_id): только ID из заранее загруженного trusted Worker Registry;
- register_driver_instance(descriptor): строго ограниченный DriverInstance descriptor, без executable path/args/process policy;
- start_driver_instance(scope): запрос Host-owned lifecycle для уже зарегистрированного DriverInstance.

Регистрация использует trusted profile/schema и durable generation ledger. Клиент дополнительно проверяет точный набор полей, типы generation/schema version, размер JSON и отсутствие секретных ключей.

## Важное ограничение запуска DriverInstance

Метод start_driver_instance присутствует в обоих Python клиентах, но текущий Rust Host намеренно отвечает:
driver_instance_start_requires_verified_process_lifecycle.

Это fail-closed ограничение: Rust ещё не связал durable HostInstanceTable transition с доказанным Worker READY/process identity, а STOP — с точным STOP ACK + OS process reap и durable STOPPED/QUARANTINED transition. Клиент не маскирует этот отказ и не выполняет fallback через subprocess.

start_worker по trusted registry ID — отдельная операция для заранее подготовленных статических Worker entries; она не заменяет динамический Artifact ID + Generation lifecycle.

## Не выполнено

- Нет интеграции DriverManager с Host Control client.
- DriverManager всё ещё содержит Python subprocess launcher, polling/event sessions и Python serial lease; их нельзя считать выведенными из эксплуатации.
- Нет полного динамического register → start → READY → Data Plane admission → stop → ACK/reap → durable state flow для всех C Worker profiles.
- Нет автоматического retry/reconciliation loop; транспортные ошибки не повторяются автоматически.
- Host Control API не является Worker ↔ Station Runtime telemetry transport.

## Приёмка

Наличие клиента и зелёные transport tests не означает завершённую миграцию Python runtime. Статус изменится только после полного lifecycle flow на Windows/Linux, fault-injection STOP/reap/fencing, интеграции DriverManager как клиента и запрета Python process/serial/protocol I/O в production.
