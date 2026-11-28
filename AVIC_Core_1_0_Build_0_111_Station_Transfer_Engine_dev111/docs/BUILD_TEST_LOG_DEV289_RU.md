# DEV289 — Modbus RTU multi-slave bus isolation

## Проблема, обнаруженная при аудите

Текущая модель с отдельным DriverInstance/Worker на каждый Modbus RTU Unit ID конфликтовала с эксклюзивной блокировкой COM-порта. Несколько slave на одной RS-485 линии не могли бы работать параллельно как отдельные DriverInstance, поскольку второй Worker не получил бы SerialPortLease. Это архитектурная ошибка модели, а не проблема настройки оборудования.

## Реализовано в ветке DEV289

1. `ModbusTcpPointBinding` получил необязательный per-binding `unit_id` (1..247).
2. DriverManager:
   - Modbus TCP запрещает per-binding Unit ID; остаётся endpoint + Unit ID на DriverInstance.
   - Modbus RTU вычисляет явный список Unit ID из bindings (неуказанные наследуют default Unit ID шины).
   - В конфигурацию C Worker передаётся `unit_ids` allowlist.
   - Один RTU DriverInstance соответствует одной физической RS-485/COM шине и удерживает одну SerialPortLease.
3. `NativeWorkerPointAdapter`:
   - формирует отдельные read batches по Unit ID, function и диапазону адресов;
   - не смешивает соседние адреса разных slave;
   - обрабатывает ошибку batch одного slave отдельно и продолжает следующие Unit ID;
   - сохраняет один Worker process на всю шину.
4. Modbus C Worker:
   - принимает ограниченный массив `unit_ids` (1..247, без дубликатов);
   - отклоняет Unit ID вне allowlist до обращения к serial transport;
   - вызывает `modbus_set_slave` перед каждым read request, а не только при первом подключении;
   - сохраняет single-unit fallback для существующих конфигураций.
5. Добавлены тесты:
   - менеджер строит `unit_ids=[7,8]` для одной RTU шины;
   - fake-worker тест подтверждает, что Unit ID 1 может завершиться ошибкой, а Unit ID 2 всё равно успешно читается тем же живым Worker;
   - native C Worker tests проверяют allowlist, запрет duplicate Unit ID и Linux PTY round-trip для Unit ID 7 и 8 на одной serial session.
6. Архитектурная документация обновлена: Modbus TCP и Modbus RTU теперь имеют разные границы изоляции.

## Ожидаемое поведение

- Один физический COM/RS-485 порт — одна эксклюзивная SerialPortLease и один C Worker.
- Несколько slave адресуются последовательно одним Worker.
- Ошибка одного slave не должна останавливать опрос следующих slave.
- Нельзя запускать второй Worker на тот же serial port.
- При смерти Worker прежний процесс должен быть завершён до нового поколения; lease остаётся у DriverInstance до подтверждённого close.

## Проверки и ограничения

- Изменения внесены в ветку `drivers/modbus-rtu-bus-isolation-dev289`.
- Локальные pytest/CMake не выполнялись.
- Native C Worker Linux PTY test добавлен, но ещё не запускался.
- Windows UCRT64 build и аппаратный RS-485 acceptance не выполнялись.
- Требуется CI Linux/Windows, sanitizer tests, serial lock/recovery tests и физическая проверка с минимум двумя Modbus RTU slave на одной линии.
- DEV289 не готов к merge до зелёного CI и аппаратной приёмки.
