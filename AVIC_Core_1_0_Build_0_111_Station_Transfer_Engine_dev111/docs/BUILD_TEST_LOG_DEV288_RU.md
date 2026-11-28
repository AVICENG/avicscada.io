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


## Продолжение DEV288 — удаление legacy Python protocol adapters

После переноса binding contracts и перехода DriverManager на C Worker удалены неиспользуемые runtime реализации:
- `avic_core/drivers/modbus_tcp_adapter.py`;
- `avic_core/drivers/bacnet_ip_adapter.py`;
- `avic_core/drivers/mqtt_adapter.py`;
- смешанный `avic_core/drivers/rust_point_adapter.py`;
- исторический `avic_core/drivers/rust_worker.py`.

Вместе с ними удалены тесты, проверявшие старые Python/Rust field adapters. Сохранено и перенесено покрытие действующего пути:
- Modbus batch planner и RTU manager тестируют `NativeWorkerPointAdapter`;
- Modbus C Worker integration tests используют `NativeDriverWorker`;
- MQTT C Worker tests используют нейтральный `MqttPointBinding` и `NativeDriverWorker`;
- BACnet FBD end-to-end тест переведён на `BacnetCWorkerPointAdapter` с fake native Worker;
- отдельные BACnet C Worker и KNX/xknx тесты остаются.

Дополнительная проверка тестовых файлов по группам driver/modbus/bacnet/mqtt/rust/knx не выявила импортов удалённых Python adapter modules. Оставшиеся совпадения `_build_mqtt_adapter` и исторические имена тестов относятся к DriverManager API/названиям тестов, а не к импорту старого protocol engine.

Остаются Python network/discovery clients в `avic_core/network` (в частности Modbus TCP и BACnet/IP), поскольку они используются инженерными диагностическими и discovery workflows. Они не импортируются DriverManager как runtime adapters. Их отдельная миграция требует анализа сценариев Discovery/UI и не должна ломать безопасное пассивное обнаружение.

Локальный pytest/CMake и CI DEV288 пока не выполнялись.


Дополнительно удалён optional Python dependency `paho-mqtt` из `pyproject.toml`: MQTT field runtime использует только Paho C Worker. В `test_driver_language_policy_dev286.py` добавлен guard, который проверяет отсутствие импортируемых legacy adapter modules и отсутствие `paho-mqtt` в packaging dependencies.


## Диагностика первого DEV287 CI прогона и MQTT исправление

PR #22 CI run `46181993481` завершился failure. Все нативные Modbus/BACnet builds и sanitizer jobs прошли; Python jobs падали на устаревшем импорте `NativeWorkerConfigurationError` из удалённого `rust_point_adapter.py`. В DEV288 тест batch planner перенаправлен на `native_worker_point_adapter.py`.

Два MQTT Mosquitto integration tests также не получили sample в Point Runtime. Broker log подтверждал, что C Worker был подписан на topic, broker отправил PUBLISH подписчику и получил PUBACK. Причина была в Core adapter: после удаления импорта legacy `MqttPointAdapter` метод `MqttCWorkerPointAdapter._extract` всё ещё делегировал payload decoding этому старому классу. Это приводило к ошибке при обработке каждого sample, несмотря на успешную MQTT доставку.

Исправлено:
- JSON/raw payload decoding, nested `value_path`, numeric scale/offset и finite checks реализованы непосредственно в `MqttCWorkerPointAdapter`;
- удалена зависимость от `MqttPointAdapter`;
- интеграционные assertions теперь включают `adapter.diagnostics()`, если sample не достиг Point Runtime.

Это исправление адресует установленную причину; успешное прохождение Mosquitto acceptance ещё не подтверждено новым CI DEV288.
