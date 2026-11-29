# DEV333 — C Worker READY negotiation without breaking Python runtime

Дата: 29.11.2026  
Ветка: `runtime/c-worker-ready-compat-dev333`  
Статус: C-код и native tests внесены; initial CI выявил только неверное ожидание driver_id в Modbus test; исправление внесено, повторный CI ожидается.

## Коллизия, которую закрываем

Python `NativeDriverWorker` сегодня требует `initialized` и `worker_version`. Безусловная замена ответа на `ready` сломала бы действующий Python runtime, пока DriverManager ещё не переведён на Rust Supervisor.

## Реализация

- BACnet, Modbus и MQTT C Workers поддерживают negotiated handshake.
- Без поля `handshake_version` сохраняется старый ответ `initialized` — обратная совместимость с текущим Python клиентом.
- При `handshake_version=1` требуется точный `driver_id` из каталога; Worker отвечает `ready` с package version, IPC contract version и консервативным набором capabilities.
- Неизвестная версия handshake и неподдерживаемый driver_id дают error, а не тихий fallback.
- Modbus Worker принимает только `modbus-tcp` или `modbus-rtu`, поскольку один C бинарник обслуживает оба catalog driver ID.
- BACnet Worker принимает только `bacnet-ip`.
- MQTT Worker принимает только `mqtt`.
- Write capability не объявляется: все три C Worker остаются read-only.

## Тесты

- Добавлен Modbus C Worker test для READY v1; прежние тесты продолжают проверять legacy Python initialize.
- BACnet IPC smoke расширен: сначала legacy lifecycle, затем новый отдельный процесс READY v1.
- Добавлен MQTT C Worker test для READY v1; существующие NativeDriverWorker и Mosquitto tests сохраняют проверку legacy mode.
- DEV333 full Core CI run #1352 (`46295620566`) выявил одну ошибку теста: Modbus READY корректно вернул выбранный catalog ID `modbus-tcp`, а тест ошибочно ожидал обобщённый `modbus`. Исправлено в commit `5be99e4f404b846722263d64a92945f310c64dbc`; C-код не менялся.
- В том же run BACnet и MQTT READY tests прошли; Rust System Runtime Linux/Windows также прошёл.
- Повторный full Core CI run #1370 (`46297259214`) pending; он должен повторно прогнать Modbus native/sanitizer/Windows, BACnet, MQTT и Python regression.

## Collision audit

- DEV333 основан на DEV332; синхронизирован с исправлением статусов DEV332 merge commit `0afa39d26f86d117abb5bfb0a1a4ecb7b3a3cedc`.
- Сравнение DEV332 → DEV333: ahead 13 / behind 0; изменены только три C Worker, два соответствующих test файла и BACnet IPC smoke tool.
- Python `NativeDriverWorker` не менялся, его legacy контракт не ломается.
- PR #38 SNMP и PR #39 KNX/XKNX остаются независимыми ветками.

## Ограничения

- Rust Supervisor launch descriptor ещё не формируется из реальных DriverManager package metadata.
- Python DriverManager всё ещё владеет процессами C Worker; Rust Supervisor пока не является единственным production owner.
- Нет автоматического повторного initialize/configure/start после рестарта, heartbeat/lease, service daemon, Control API и полной C→Rust→Python E2E приёмки.
- Не объединять DEV332/DEV333 в production stack до зелёного CI обеих веток и совместной E2E проверки.

## Решение

DEV333 сохраняет совместимость текущего Python клиента и добавляет строгий READY режим для будущего Rust Supervisor. Это wire-protocol migration, не dual-owner fallback.
