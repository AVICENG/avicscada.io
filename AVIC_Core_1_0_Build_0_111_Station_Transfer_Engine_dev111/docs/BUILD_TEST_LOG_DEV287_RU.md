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


## Продолжение DEV287 — выделение Native Worker и Modbus adapter

В ветке дополнительно выполнены следующие изменения:

1. Добавлен `avic_core/drivers/native_worker.py`:
   - универсальный subprocess/IPC supervisor переименован в `NativeDriverWorker`;
   - исключение переименовано в `NativeWorkerError`;
   - диагностические сообщения и имена потоков больше не называют процесс Rust Worker;
   - модуль не реализует полевые протоколы, он обслуживает жизненный цикл native worker.
2. BACnet C Worker и MQTT C Worker переведены на `NativeDriverWorker`.
3. Добавлен `avic_core/drivers/native_worker_point_adapter.py`:
   - адаптер поддерживает только Modbus TCP/RTU;
   - удалены из нового адаптера ветви BACnet и KNX;
   - используется нейтральный `decode_registers`;
   - один DriverInstance соответствует одному изолированному C Worker;
   - transport/read error помечает точки BAD_COMMUNICATION, но сам по себе не перезапускает живой процесс;
   - новый процесс запускается только после подтверждения, что предыдущий процесс завершён;
   - generation увеличивается перед созданием нового процесса;
   - задержки перезапуска: 250/500/1000 мс, затем circuit-open с медленной пробой раз в 60 секунд; счётчик подряд неудачных запусков ограничен тремя.
4. `DriverManagerService` переключён с исторического смешанного `RustDriverPointAdapter` на `NativeWorkerPointAdapter` для Modbus TCP/RTU.
5. BACnet C Worker и MQTT C Worker больше не импортируют supervisor из `rust_worker.py`. MQTT C Worker также переведён на нейтральные `MqttPointBinding` и `mqtt_topic_matches`, не импортирует legacy Python/Paho adapter.
6. Обновлены regression tests Modbus C Worker, RTU manager, batch planner, MQTT C Worker и supervisor.
7. Добавлены проверки `tests/test_native_worker_point_adapter_dev287.py`: пакетное чтение contiguous points, публикация GOOD, отсутствие рестарта при транспортной ошибке живого процесса, reaping старого процесса до старта следующего generation.

## Текущий охват и незавершённая очистка

- `DriverManagerService` больше не зависит от binding dataclasses из старых Python Modbus/BACnet/MQTT adapter modules.
- Modbus C Worker путь менеджера использует новый adapter только для Modbus TCP/RTU.
- BACnet C Worker и MQTT C Worker используют нейтральный supervisor.
- Старый `rust_point_adapter.py` и `rust_worker.py` ещё присутствуют для исторических тестов/совместимости; их дальнейшее удаление допустимо только после переноса всех тестов и call sites.
- Старые Python Modbus/BACnet/MQTT protocol clients и Python BACnet discovery/network code ещё не удалены. Их зависимости должны быть разделены между инженерным discovery/tooling и field runtime до удаления.
- Rust protocol source tree пока не удалён. Отдельный аудит Cargo, CI, scripts, package data и tests необходим, чтобы убрать только протокольные Rust реализации, не затронув C Worker source directories.

## Проверки

- Regression tests добавлены/перенаправлены, но локальный pytest не запускался.
- DEV287 CI ещё не запускался; PR пока не создан.
- DEV286 CI run `46180957021` на предыдущем PR остаётся в очереди на момент этой записи; он не является проверкой DEV287.
- Hardware acceptance и длительный soak не выполнялись.


## Актуальная фиксация ветки перед CI

- Новые файлы: `drivers/native_worker.py`, `drivers/native_worker_point_adapter.py`, `drivers/binding_contracts.py`, `drivers/value_conversion.py`, `drivers/mqtt_topics.py`.
- Manager для Modbus TCP/RTU теперь создаёт только `NativeWorkerPointAdapter`, который принимает только `modbus-tcp` и `modbus-rtu`; BACnet/KNX ветви в нём отсутствуют.
- BACnet C Worker и MQTT C Worker используют `NativeDriverWorker`; MQTT C Worker использует нейтральные binding/topic utilities.
- Старый смешанный adapter не удалён, но DriverManager больше его не импортирует.
- Документация архитектуры обновлена: указана реальная граница изоляции Modbus — один endpoint/Unit ID/serial configuration на один DriverInstance и C Worker; внутри одного Worker мульти-slave scheduler пока не реализован.
- Новые и перенаправленные тесты подготовлены для GitHub CI. Локальная проверка не проводилась, поэтому успешное прохождение тестов не заявляется.


## Общая CLI-регрессия, обнаруженная при проверке DEV286

В соседнем PR #21 CI обнаружил устаревший вызов `CoreApplication(..., rust_worker_command=...)` в `avic_core/__main__.py`. Исправлено и в этой ветке: CLI использует `--c-worker` и `c_worker_command`. Это исправление необходимо для полного тестового набора независимо от нового native adapter. CI DEV287 для актуального HEAD после этой правки должен подтвердить результат; локальный pytest не выполнялся.
