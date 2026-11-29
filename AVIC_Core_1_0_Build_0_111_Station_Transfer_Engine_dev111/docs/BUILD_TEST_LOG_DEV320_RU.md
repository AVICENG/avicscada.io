# AVIC BACnet C Worker — DEV320 CI и устойчивость simulator acceptance

Дата: 29.11.2026  
Ветка: `ci/isolate-pr-matrices-bacnet-dev320`

## DEV320.1 — диагностика нестабильного Who-Is simulator acceptance

- CI run #1255 / ID `46276326293` завершился с одной ошибкой в `BACnet/IP C Worker native build / ubuntu-latest`, шаг `Test actual BACnet C Worker ReadProperty ACK and Error`.
- Предшествующий C Worker IPC smoke завершился успешно: initialize/configure/start/status/discover/stop/shutdown, диапазон Discovery, отказ секретам, invalid IPv4 и `write_disabled=1`.
- Фактическая ошибка simulator integration: `bacserv Device Instance 123 not found by C Who-Is: []`. Скрипт ожидал фиксированные 750 мс после spawn и выполнял ровно один Who-Is с timeout 1500 мс. Это оставляло race на готовность UDP listener bacserv.
- Исправление: повторять реальный C Worker `discover` до 5 попыток, каждая с timeout 1500 мс и паузой 250 мс между пустыми результатами; перед каждой попыткой проверять, что bacserv жив. Sequence IPC строго монотонный и продолжает увеличиваться для всех следующих ReadProperty/Shutdown запросов.
- Acceptance не ослаблен: тест по-прежнему требует найти Device Instance 123, проверить source IP/port и Vendor ID, затем выполнить ReadProperty ACK, BACnet Error, Device Object_List и штатный shutdown. После исчерпания ограниченных попыток тест завершается ошибкой, а не считает пустой Discovery успехом.

## DEV320.2 — CI concurrency

- Workflow concurrency group изолируется по номеру PR, чтобы независимые acceptance matrices не отменяли друг друга.
- Полная Python/C матрица и критерии acceptance не меняются.

## Статус

- Исправление harness отправлено в CI; полный Linux/Windows matrix ожидает повторного результата.
- Изменения не затрагивают BACnet protocol engine и не разрешают write/control: C Worker остаётся read-only.
- PR остаётся Draft до зелёного CI.
