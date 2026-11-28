# DEV287 — Разделение контрактов драйверов и native worker

## Назначение

Начат безопасный этап очистки смешанной Python/Rust протокольной архитектуры после закрепления C-only политики в DEV286. Этот этап не удаляет старые протокольные реализации: сначала отделяются общие контракты и преобразование значений, чтобы последующее удаление legacy-клиентов не ломало Core и C Worker adapters.

## Реализовано в ветке DEV287

1. Добавлен `avic_core/drivers/binding_contracts.py`.
   - Вынесены неизменяемые контракты `ModbusTcpPointBinding`, `BacnetIpPointBinding`, `MqttPointBinding`.
   - Сохранены проверки адресов, функций чтения, типов, диапазонов, QoS, MQTT wildcard и конечности scale/offset.
   - Модуль не импортирует сетевые клиенты и не выполняет I/O.
2. Добавлен `avic_core/drivers/value_conversion.py`.
   - Вынесен `decode_registers` из сетевого модуля Modbus.
   - Модуль содержит только преобразование значений и не открывает транспорт.
3. `DriverManagerService` переведён на импорт binding contracts из нейтрального модуля.
4. Существующий worker point adapter переведён на импорт decoder из нейтрального модуля; таким образом его путь к декодированию больше не зависит от Python Modbus TCP client module.
5. Добавлен `tests/test_native_binding_contracts_dev287.py`: проверки валидных контрактов, отказа на некорректной конфигурации, преобразования регистров и использования новых контрактов менеджером.

## Архитектурные ограничения, которые сохраняются

- Все полевые протоколы, кроме KNX, должны работать через native C Worker.
- KNX остаётся единственным Python/xknx протоколом.
- Rust не является полевым protocol engine. Допустимая роль — только общая инфраструктура supervisor/IPC, после переименования и проверки всех зависимостей.
- Read-only сохраняется.
- Устаревшие Python Modbus/BACnet/MQTT модули и смешанный `RustDriverPointAdapter` пока остаются в дереве. Они не удаляются в этом промежуточном коммите, чтобы не сломать исторические unit tests и UI/discovery импорты до полного аудита зависимостей.
- Следующие шаги: выделить `NativeWorkerPointAdapter` только для Modbus TCP/RTU; переименовать универсальный subprocess supervisor и его импорты во всех C Worker adapters; убрать Rust BACnet/KNX/Modbus protocol code и старые Python protocol clients после миграции всех call sites; затем усилить Modbus reconnect/serial ownership tests.

## Проверки и статус

- Изменения записаны в ветку `drivers/native-worker-cleanup-dev287`.
- Добавлен regression test module, но локальный pytest в этой сессии не запускался.
- CI для DEV287 ещё не запускался: Draft PR не создан, ветка находится в подготовке.
- Аппаратная приёмка BACnet/Modbus/KNX не выполнялась.
- Не заявляется, что legacy-код уже удалён или что DEV287 готов к merge.

## Известные ограничения

- `RustDriverPointAdapter` всё ещё содержит исторические ветви BACnet и KNX, несмотря на то, что текущий DriverManager маршрутизирует BACnet в BACnet C Worker, KNX — в xknx, Modbus — в C Worker.
- Универсальный supervisor всё ещё называется `RustDriverWorker`; имя историческое и вводит в заблуждение, хотя сам модуль управляет subprocess/IPC и не реализует протокол.
- Старые Python adapter modules содержат как binding dataclasses, так и прежние протокольные реализации. Binding dataclasses уже вынесены, но файлы пока не удалены.
