# BACnet/IP C Worker — руководство по эксплуатации AVIC Core

## Назначение

BACnet/IP сетевой обмен выполняет native C Worker на базе Steve Karg BACnet Stack. Python UI/API и DriverManager выполняют проверку входных данных, инженерные операции, классификацию устройств, аудит и передачу результатов в Point Runtime. Python BACnet socket client не используется в активных UI/API маршрутах.

В текущем этапе C Worker работает как read-only:
- Who-Is / I-Am Discovery;
- ReadProperty для Device Object и других BACnet объектов;
- чтение Object_List по array index;
- чтение Present_Value, Units и Status_Flags;
- BACnet write services отключены и не должны использоваться.

## Регистрация исполняемого файла

Администратор задаёт абсолютный путь к собранному исполняемому файлу через переменную окружения процесса AVIC:

**Windows PowerShell**
```powershell
$env:AVIC_BACNET_C_WORKER = "C:\AVIC\bin\avic-bacnet-c-worker.exe"
```

**Linux**
```bash
export AVIC_BACNET_C_WORKER=/opt/avic/bin/avic-bacnet-c-worker
```

Переменная должна быть доступна процессу AVIC до запуска приложения. На Linux файл должен иметь право исполнения. Путь проверяется при старте приложения и регистрируется в DriverManager.

- Если переменная задана, но путь неверный, приложение не должно переходить на другой BACnet движок.
- Если переменная отсутствует, BACnet операции завершаются fail-closed с понятной ошибкой.
- Автоматического fallback на Python BACnet client нет.
- Нельзя подменять бинарный файл во время активных DriverInstance.

## Выбор сетевого интерфейса

Инженер выбирает сетевой интерфейс в Network Manager / BACnet Discovery. AVIC передаёт в C Worker обе характеристики выбранного адаптера:
- Windows: выбранный IPv4 адрес через BACNET_IFACE;
- Linux: имя интерфейса через BACNET_IFACE.

Для первичного Discovery используется отдельный network-scoped C Worker, не требующий предварительно импортированного контроллера. Локальный UDP порт выбирается динамически и не должен совпадать с целевым BACnet UDP портом.

Явная unicast-инспекция устройства может работать через таблицу маршрутизации компьютера. Broadcast Discovery остаётся привязанным к выбранной локальной сети; маршрутизация broadcast/BBMD не подразумевается.

## Операции и ограничения

| Операция | Путь API | Ограничения |
|---|---|---|
| Who-Is / I-Am | `POST /api/network/bacnet/discover` | timeout 1–10 с на уровне API; до 512 устройств; необязательный диапазон Device Instance |
| Device inspection | `POST /api/network/bacnet/inspect` | IPv4 unicast; Object_List cap 1–4096; чтение без записи |
| Повторная инспекция перед импортом | `POST /api/projects/stations/devices/import` | повторное чтение через C Worker до импорта |
| Ручное чтение точек | `POST /api/engineering/devices/{device_id}/read-values` | не более 40 точек за вызов; Present_Value, Units, Status_Flags, Reliability |

Discovery и инспекция не изменяют конфигурацию контроллера. Успешное чтение значения не означает разрешение на управление.

## Качество точек

- GOOD присваивается только при корректном Present_Value, успешно прочитанных Status_Flags без fault/override/out-of-service и Reliability = no-fault-detected (enum 0).
- Status_Flags или Reliability недоступны/некорректны — UNCERTAIN.
- Стандартное ненулевое BACnet Reliability enum (1..23) в inspection snapshot — UNRELIABLE; неизвестное/вне диапазона значение остаётся UNCERTAIN.
- Fault bit в Status_Flags — BAD_COMMUNICATION.
- Overridden — UNCERTAIN.
- Out_Of_Service — DISABLED.
- Ошибка ReadProperty/IPC — COMM_LOST в результате ручного чтения; точка получает BAD_COMMUNICATION.

Точки с качеством, отличным от GOOD, не должны использоваться для управляющих действий.

## Идентификация устройств

DeviceIdentityResolver остаётся общей функцией для протоколов. Manufacturer, model, firmware, source и confidence хранятся отдельно. Vendor ID может подтвердить производителя, но не должен использоваться для угадывания модели. Неизвестные значения остаются UNKNOWN / null.

Дубликаты Device Instance с разными IP/UDP endpoints помечаются как конфликт. Неоднозначные адресные привязки не должны молча перезаписываться.

## Известные ограничения

- Текущий C value codec декодирует строго один BACnet application value. Сложные constructed/context-specific значения Schedule пока возвращаются как property errors; это не должно маскироваться фиктивным значением.
- Для реальной сети с несколькими NIC необходима отдельная проверка Windows и Linux; тест на симуляторе не заменяет проверку на Trend BACnet контроллере.
- C Worker пока запускается через Python NativeDriverWorker/DriverManager. Передача полного владения процессами Rust Supervisor остаётся отдельной задачей.
- Python BACnet implementation сохранена как legacy/test oracle до завершения полного runtime consumer audit и принятия миграции.

## Условия приёмки

Не считать BACnet C path принятым, пока не подтверждены:
1. Windows и Linux build C Worker;
2. Python regression tests и C IPC tests;
3. Who-Is/I-Am simulator integration;
4. ReadProperty обычного значения, Object_List array index 0/1/N, malformed ObjectIdentifier;
5. BACnet Error, Abort, Reject, timeout, duplicate Device Instance;
6. Address binding на нескольких сетевых интерфейсах;
7. отсутствие write services и Python protocol fallback;
8. реальная проверка на Trend BACnet controller;
9. зелёный CI и актуальный русский build/test journal.

## Архитектурное правило AVIC Core

Общий нормативный документ: [`PROTOCOL_RUNTIME_ARCHITECTURE_RU.md`](PROTOCOL_RUNTIME_ARCHITECTURE_RU.md). BACnet protocol I/O исполняется только C Worker; Rust — целевой Supervisor процессов; Python — Core/инженерный слой. KNX является единственным утверждённым Python protocol-engine исключением. Автоматический Python fallback для BACnet запрещён.


## DEV319.5 — BACnet Reliability в качестве точек

- Point read теперь проверяет BACnet `Reliability` (property 103) наряду с `Present_Value` и `Status_Flags`.
- Отсутствующая/неподдерживаемая Reliability или любое значение, отличное от `no-fault-detected` (enum 0), не позволяет присвоить качество `GOOD`; результат понижается до `UNCERTAIN`.
- Существующие приоритеты `DISABLED`, `BAD_COMMUNICATION` и `UNCERTAIN` по Status_Flags сохранены.
- Добавлены регрессионные тесты для faulted и отсутствующей Reliability. Подтверждение — после полного CI новой ревизии PR #33.


## Ограничение времени BACnet inspection и point read

- `BacnetCWorkerInspector` ограничивает суммарное время операции параметром `operation_timeout_seconds` (по умолчанию 120 секунд, допустимо 0.1–900 секунд).
- При истечении срока `inspect()` возвращает частичный read-only snapshot с `complete=false`, `timed_out=true` и диагностикой, а не продолжает опрос неопределённо долго.
- Пакетное чтение точек также соблюдает общий deadline; необработанные остаточные точки помечаются `COMM_LOST`, а не получают старые/предположительные значения.
- Межзапросная пауза не может бесконечно отодвигать deadline. Один уже начатый IPC/ReadProperty запрос может завершиться в пределах своего отдельного timeout.


### Дополнительные проверки качества inspection snapshot

- Inspection snapshot и batch point read используют одинаковую интерпретацию Status_Flags: IN_ALARM не понижает качество; FAULT → BAD_COMMUNICATION; OVERRIDDEN → UNCERTAIN; OUT_OF_SERVICE → DISABLED.
- Reliability принимается как no-fault только при точном enum integer 0 или явной строке `no-fault-detected`; boolean `false` и другие типы не считаются enum 0.
- Регрессионные тесты покрывают faulted/missing Reliability, malformed Status_Flags и все четыре бита статуса.


### DEV319.11 — различение faulted Reliability и неизвестного значения

- Исправлено расхождение между regression test и inspection snapshot: стандартные BACnet Reliability enum 1..23 теперь дают качество `unreliable`, а не общее `uncertain`.
- Enum 0 / явная строка `no-fault-detected` остаются единственными значениями, допускающими GOOD при корректных Status_Flags.
- Отсутствующая, malformed, boolean, неизвестная строка и enum вне стандартного диапазона остаются UNCERTAIN; UNKNOWN не превращается в подтверждённую неисправность.
- Status_Flags сохраняет приоритет: OUT_OF_SERVICE → DISABLED; FAULT → BAD_COMMUNICATION; OVERRIDDEN → UNCERTAIN; IN_ALARM само по себе качество не понижает.
- Автоматическая регрессия на предыдущем HEAD выявила этот дефект в Linux Python 3.11 и 3.13; исправление ожидает повторного CI.
