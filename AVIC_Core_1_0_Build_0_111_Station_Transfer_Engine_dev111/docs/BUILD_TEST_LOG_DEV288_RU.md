# DEV288 — Удаление Rust protocol engine и перенос native C Workers

## Цель

Удалить из репозитория недопустимые Rust-реализации полевых протоколов и сделать расположение C Worker исходников однозначным. Общая инфраструктура запуска Worker остаётся Python `NativeDriverWorker`; ни один полевой протокол не реализуется на Rust.

## Выполнено в ветке DEV288

1. Перенесены исходники native C Workers и probes из:
   `rust/avic-communication-engine/`
   в:
   `native-workers/`
2. Перенесены без изменения содержимого:
   - `native-workers/c-worker` — libmodbus C Worker;
   - `native-workers/bacnet-c-worker` — BACnet/IP C Worker и typed value codec tests;
   - `native-workers/mqtt-c-worker` — Paho MQTT C Worker;
   - `native-workers/bacnet-stack-probe`;
   - `native-workers/mqtt-paho-c-probe`;
   - `native-workers/opcua-native-probe`.
3. Удалён Cargo crate `avic-communication-engine`, включая:
   - Cargo.toml;
   - Rust Modbus TCP client и benchmark;
   - Rust BACnet/IP client;
   - Rust KNXnet/IP client;
   - универсальный Rust `avic-driver-worker`;
   - Rust IPC crate, который больше не используется runtime.
4. GitHub Actions workflow переведён на новые `native-workers/...` пути. Проверено текстовым аудитом workflow: старых ссылок `rust/avic-communication-engine` не осталось; 13 путей сборки/тестов теперь указывают на native C tree.
5. Архитектурная документация дополнена разделом DEV288.

## Архитектурный результат

- Rust protocol engines больше не присутствуют в Cargo crate AVIC.
- Python `NativeDriverWorker` остаётся process/IPC supervisor, а не protocol engine.
- Полевые протоколы BACnet, Modbus и MQTT реализуются C Workers.
- KNX остаётся единственным Python/xknx протоколом.
- OPC UA и Siemens S7 не объявляются готовыми драйверами только потому, что существуют native probes: необходимы полноценные C Workers и acceptance.

## Что ещё не удалено

- Python legacy adapter files `modbus_tcp_adapter.py`, `bacnet_ip_adapter.py`, `mqtt_adapter.py`.
- Python legacy mixed adapter `rust_point_adapter.py` и исторический supervisor wrapper `rust_worker.py`.
- Python network/discovery clients в `avic_core/network`; требуется отдельно разделить полевой runtime от диагностических/discovery инструментов и решить, какие из них должны перейти на C Worker.
- Эти файлы не являются разрешённым fallback в DriverManager; их окончательное удаление требует переноса/замены оставшихся тестов и call sites.

## Проверки и статус

- Все новые пути C source tree присутствуют в Git tree.
- Старый Cargo manifest и Rust source tree удалены.
- Workflow обновлён на новые пути, но сборка на Linux/Windows ещё не запускалась для DEV288.
- Локальный pytest и CMake build не выполнялись.
- Hardware acceptance и soak не выполнялись.
- DEV288 не готов к merge до полного CI, package audit и review.
