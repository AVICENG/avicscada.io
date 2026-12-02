# DEV405 — строгая конфигурационная схема Modbus TCP / RTU C Workers

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: IMPLEMENTED / exact-HEAD CI PENDING

## Изменение

Для двух отдельных исполняемых файлов:
- `avic-modbus-tcp-c-worker`
- `avic-modbus-rtu-c-worker`

в C Worker добавлена fail-closed проверка точного набора ключей configure payload.

### Modbus TCP
Разрешены только:
- `protocol`
- `host`
- `port`
- `unit_id`
- необязательный `timeout`

### Modbus RTU
Разрешены только:
- `protocol`
- `serial_port`
- `baud_rate`
- `unit_id`
- `parity`
- `data_bits`
- `stop_bits`
- необязательные `timeout`, `rts_mode`, `unit_ids`

Неизвестный ключ, включая произвольную дополнительную настройку, приводит к `INVALID_CONFIGURATION`. Наличие `timeout` с типом, отличным от JSON number, также отклоняется. Ранее нечисловое значение могло быть проигнорировано с использованием значения по умолчанию; теперь это запрещено.

## Регрессии

В `tests/test_c_modbus_worker_dev223.py` добавлен compiled-worker negative test для:
- неизвестного ключа в Modbus TCP config;
- неизвестного ключа в Modbus RTU config;
- строкового вместо числового значения timeout.

Architecture Gate дополнен обязательными маркерами реализации и регрессионного теста. Это предотвращает незаметное удаление strict schema в следующих изменениях.

## Архитектурная сверка

- Отдельные TCP и RTU бинарники и compile-time transport guard сохранены.
- Никакой Python protocol fallback не добавляется.
- Worker остаётся read-only; write/command path не расширялся.
- STOP v1, terminal post-STOP fence и Supervisor-owned process lifecycle не менялись.
- C Worker не получает право самостоятельно владеть serial lease или освобождать его.
- Rust Supervisor остаётся единственным владельцем lifecycle; RTU Serial Lease пока не мигрирован из Python и остаётся блокером production acceptance.
- Worker Data Plane не менялся; телеметрия не проксируется через Supervisor.
- BACnet/IP и MS/TP не затронуты.

## Тестовый статус

Изменения закоммичены в PR #124. После последнего изменения Architecture Gate, Rust Supervisor, BACnet/IP, BACnet MS/TP, Worker Data Plane SDK и AVIC Core CI были перезапущены/поставлены в очередь на точном HEAD. До получения результатов jobs они считаются PENDING; pass не заявляется.

Предусмотренные Modbus CI jobs в `avic-core-ci.yml`:
- Ubuntu native C build + compiled-worker pytest;
- ASan + UBSan + LeakSanitizer native build + compiled-worker pytest;
- Windows UCRT64 native build + compiled-worker pytest.

## Оставшиеся ворота

1. Получить все exact-HEAD CI результаты, исправить каждый реальный failure.
2. Передавать process lifecycle Modbus экземпляров в Rust Host Control / Supervisor.
3. Реализовать Rust-owned exclusive Serial Lease для RTU на Linux и Windows; lease удерживать в STARTING/RUNNING/STOPPING/QUARANTINED и освобождать только после подтверждённого reap и cleanup handles.
4. Перевести телеметрию на прямой Worker Data Plane v1 в Station Runtime.
5. Fault injection: lost/duplicate ACK, process exit before ACK, containment failure, reap timeout, unplug/replug и serial contention.
6. Аппаратные тесты и длительный soak.

DEV405 усиливает границу конфигурации, но не объявляет Modbus TCP/RTU production accepted.
