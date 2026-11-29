# AVIC Core 1.0 — журнал DEV300
Дата: 29.11.2026
Ветка: `drivers/bacnet-network-discovery-dev300`
Статус: реализация первичного BACnet Discovery через отдельный C Worker добавлена; CI, simulator и hardware acceptance ожидаются.

## Цель
Убрать Python BACnet protocol client из пути первичного Discovery без потери пользовательского API и без зависимости от уже импортированных устройств.

## Реализовано
- Добавлен `BacnetCWorkerDiscovery`: отдельный network-scoped one-shot worker, запускаемый по явному запросу инженера.
- Первичный Who-Is больше не зависит от наличия активного per-device C Worker. Это устраняет блокирующее ограничение `BacnetCWorkerPointAdapter.discover()`, который использовал первый существующий device worker.
- Worker получает отдельный ephemeral local UDP port, чтобы не занимать BACnet/IP порт 47808 и не конфликтовать с другим экземпляром AVIC.
- В C Worker добавлена поддержка пары `interface_name/interface_ipv4`; Linux получает имя интерфейса, Windows — выбранный IPv4 адрес через стандартную переменную Steve Karg `BACNET_IFACE`.
- C Worker продолжает ограничивать timeout и max_results, использует read-only Who-Is/I-Am и не добавляет write команды.
- Путь к native executable задаётся администратором через `AVIC_BACNET_C_WORKER`; если переменная задана неверно, приложение не стартует, а если не задана — Discovery завершается fail-closed без Python fallback.
- DriverManager предоставляет публичный fail-closed метод `discover_bacnet_network`. Если C executable не зарегистрирован, Python protocol fallback не запускается.
- API `POST /api/network/bacnet/discover` переведён на новый C Worker путь. Формат основных полей ответа сохранён; добавлен флаг конфликта Device Instance.
- Сохранены DiscoveryHistory, выбранный интерфейс, MAC, subnet и общий DeviceIdentityResolver. Vendor ID 91 разрешается в Trend Control Systems; неизвестный Vendor ID остаётся UNKNOWN, модель не угадывается.
- Добавлены unit tests для standalone запуска, диапазонов, лимитов, identity enrichment и гарантированного закрытия worker.

## Проверки и статус
- Изменения зафиксированы в Git; локальная сборка C и запуск pytest в этой сессии не выполнялись.
- Ожидаются GitHub Actions: Python regression, BACnet C Worker Linux/Windows build, IPC tests, simulator integration и sanitizer jobs.
- Не объявлять DEV300 пройденным до зелёного CI и проверки реального BACnet контроллера.

## Известные ограничения / следующие действия
- `POST /api/network/bacnet/inspect` пока остаётся на Python BACnet client и требует отдельного C-backed inspection path.
- Отдельные существующие маршруты чтения значений и тесты могут всё ещё использовать Python BACnet client. Удалять `BacnetIpClient` и Python BACnet tests до миграции всех потребителей нельзя.
- Проверить реальное связывание `BACNET_IFACE` в Windows и Linux на нескольких NIC и проверить, что ephemeral port получает I-Am ответы в реальной сети.
- Проверить конфликт Device Instance: неоднозначный endpoint должен быть виден в Discovery, но не должен допускаться к ReadProperty / импорту без явного разрешения конфликта.
- Следующий шаг: C-backed one-shot device inspection (Device Object properties + bounded Object_List pagination), затем миграция оставшихся Python protocol execution paths и только после этого их удаление.

## DEV301 — C-backed Device Inspection (29.11.2026)

### Реализовано
- Добавлен `BacnetCWorkerInspector`: отдельный одноразовый C Worker для unicast-инспекции устройства; не требует предварительного импорта контроллера.
- Через C IPC `ReadProperty` читаются Device Object identity: Object_Name, Vendor_ID, Vendor_Name, Model_Name, Firmware_Revision.
- `Device.Object_List` читается через array index 0 (count) и элементы 1..N. Каждая запись проверяется как BACnet ObjectIdentifier; лимит жёстко ограничен `max_objects` (1..4096).
- Для поддерживаемых аналоговых/дискретных объектов и Schedule читаются Object_Name, Description, Present_Value, Units, Status_Flags, Reliability, Out_Of_Service и свойства расписаний. Ошибка отдельного свойства сохраняется рядом со значением, а не скрывается.
- Качество не объявляется GOOD, если Present_Value или диагностические Status_Flags/Reliability не удалось прочитать; в таком случае возвращается UNKNOWN/UNCERTAIN либо диагностический статус.
- Сохранён rate limit 2 ReadProperty/сек по умолчанию. Инспекция не содержит BACnet write services.
- DriverManager предоставляет fail-closed `inspect_bacnet_device`; отсутствие C executable не включает Python fallback.
- Маршруты `/api/network/bacnet/inspect` и повторная инспекция в `/api/projects/stations/devices/import` переведены на C Worker. API-ответ инспекции сохраняет поля identity, objects, point_snapshots, warnings и object_count.
- Обновлён тест routed-unicast API: он проверяет вызов DriverManager, а не Python BACnet client.
- Добавлены unit tests на чтение identity/Object_List/каталога, превышение Object_List cap, некорректный ObjectIdentifier и обязательное закрытие процесса.

### Остаток Python-протокольного исполнения
- В UI API ещё остаётся один прямой Python BACnet read path для ручного чтения значений точек устройства (ограничение 40 точек). Это следующий перенос DEV302.
- После миграции этого пути проверить тесты всех network safety/read-only flows и только тогда удалять `BacnetIpClient` из runtime/API. Не удалять Python domain parser/models, если они нужны для совместимости данных и тестов.

### Проверки
- Локальный pytest и сборка C в этой сессии не запускались; новые тесты добавлены, но не объявляются пройденными.
- Нужны CI Linux/Windows, C simulator ReadProperty (включая Array Index 0/1, malformed ObjectIdentifier, Error/Abort/Reject/timeout), sanitizer и реальная проверка на Trend BACnet controller.
- DEV301 не принят до зелёного CI и проверки оборудования.

## DEV302 — C-backed ручное чтение значений точек (29.11.2026)

### Реализовано
- Добавлен bounded `read_points()` в C-backed BACnet inspector для явного ручного чтения до 40 точек одного устройства.
- Для каждой точки C Worker читает Present_Value, Units и Status_Flags. При отсутствии/ошибке Status_Flags качество понижается до UNCERTAIN; Out_Of_Service → DISABLED; Fault → BAD_COMMUNICATION; Overridden → UNCERTAIN.
- Сохранено ограничение 40 точек на один запрос, проверка Native Identity, unique point IDs и rate limit 2 запроса/сек.
- DriverManager предоставляет fail-closed `read_bacnet_points_once`.
- Ручной API чтения значений переведён на C Worker; значения и качество записываются в существующий repository Point, аудит сохраняется. Пустой список точек не запускает процесс.
- Из UI API удалены импорты `BacnetIpClient`, `BacnetIpNetworkConfig` и `DiscoveryPolicy`. В `app.py` больше нет прямых вызовов Python BACnet protocol client.

### Оставшиеся работы
- Python BACnet implementation и старые unit/integration tests пока остаются в репозитории как legacy/test oracle. Перед удалением требуется поиск всех runtime consumers за пределами UI API, миграция сетевых safety workflows и проверка пакетных entry points.
- Следующий этап: инвентаризация всех импортов/вызовов `BacnetIpClient` в runtime (не тестовых файлов), удаление или изоляция неиспользуемого Python executor, проверка конфликтов Device Instance при чтении/импорте и интеграция C worker под Rust Supervisor, когда локальный Rust endpoint будет готов.

### Проверки
- Добавлены тесты read-once: успешные значения, Status_Flags quality, недоступность диагностики → UNCERTAIN, дубликаты point IDs и предел 40 точек.
- Локальный pytest и компиляция C в этой сессии не выполнялись. GitHub CI и simulator/hardware acceptance пока не подтверждены.
- Нельзя объявлять DEV300–302 принятыми или удалять Python implementation до зелёного Windows/Linux CI, C simulator и реального контроллера.

### DEV302 — дополнительная регрессия
- Обновлён `test_network_api_dev27.py`: BACnet Discovery API тестирует DriverManager C Worker путь, а не Python `BacnetIpClient`.
- Обновлён `test_engineering_tree_values_dev39.py`: ручное чтение точек тестируется через C-backed `read_bacnet_points_once`.
- Обновлён routed-unicast тест DEV92 для C-backed инспекции.
- В актуальном `avic_core/ui/app.py` прямых вызовов `BacnetIpClient`, `BacnetIpNetworkConfig`, `DiscoveryPolicy` и `BacnetDeviceInspector` не осталось. Legacy Python BACnet implementation, экспорт из network package и unit tests пока сохранены; удаление будет отдельным этапом после runtime consumer audit и CI.

- DEV302 дополнительно: перед передачей Present_Value/Units/Status_Flags в Point используется строгий общий typed-value decoder C BACnet adapter; некорректный тип/NaN/невалидное представление не публикуется как GOOD.
- Обновлены legacy API regression tests DEV27 и DEV39: они больше не monkeypatch-ят Python BACnet client, а проверяют вызовы C-backed DriverManager. DEV92 routed inspection test также переведён на новый контракт.
- Ограничение инспекции: BACnet расписания содержат constructed/context-specific значения. Текущий C value codec строго декодирует одиночные application values; сложные schedule структуры пока останутся с явными property errors до отдельного безопасного typed decoder.

### DEV302 — исправление BACnet Property ID
- Исправлены стандартные свойства Device Object: `Vendor_Identifier = 120`, `Vendor_Name = 121` в C Inspector, старом Python BACnet identity reader и каталоге `bacnet_properties.PROPERTY_IDS`.
- Тесты C inspector переведены на корректные идентификаторы. Это устраняет риск читать соседние, не относящиеся к производителю свойства как Vendor ID/Name.


## DEV303 — разбор фактического CI (29.11.2026)

### Обнаруженные блокеры по run 46249800589 / commit `0c78e335`
- Python 3.11/3.12/3.13 на Linux и Windows: один и тот же тест `test_network_discovery_starts_standalone_worker_without_device_workers` ожидал строку `UNKNOWN`, тогда как общий `DeviceIdentityResolver` по контракту возвращает `manufacturer=None` и `confidence=unknown` для неизвестного Vendor ID. Исправлен тест: неизвестный производитель остаётся отсутствующим, достоверность явно `unknown`; фиктивная строка не вводится.
- Linux actual C Worker + bacserv simulator: Who-Is завершился пустым списком (`Device Instance 123 not found`). Компиляция Linux C Worker, IPC lifecycle/negative tests и sanitizer job прошли; но реальный C Worker simulator acceptance провалился до ReadProperty ACK. Это самостоятельный сетевой блокер.
- Windows UCRT64 C Worker build и IPC lifecycle/negative tests прошли. Это не доказывает Windows BACnet/IP обмен с контроллером.
- BACnet ASan/UBSan/LSan job прошёл; Python regression suite содержит ровно один повторяющийся assertion failure на всех матрицах. Остальные Python тесты: 31 579–31 582 passed в зависимости от матрицы и числа skipped.

### DEV303 корректировки
- Тест unknown identity приведён к контракту `DeviceIdentityResolver`: manufacturer/model остаются `None`, confidence=`unknown`.
- В simulator integration configure IPC теперь передаёт выбранную пару `interface_name/interface_ipv4` явно, а не полагается только на унаследованную переменную окружения. Задержка старта bacserv увеличена до 1.5 секунды для устранения возможной гонки готовности процесса.
- Это диагностическая корректировка, а не доказанное исправление пустого Who-Is. Требуется новый CI run; если Who-Is снова пустой, следующий шаг — снять и сохранить stdout/stderr bacserv, интерфейс/адрес/порт и трассу UDP (Who-Is и I-Am) в CI, затем исправлять конкретную причину.

### Статус
- PR остаётся Draft, не сливать.
- Новый CI для DEV303 ещё не выполнен; локальные pytest/C build не запускались.
- Нельзя считать BACnet discovery принятой до прохождения actual C Worker simulator на Linux и подтверждения Windows/Linux + Trend hardware acceptance.


## DEV303 — аудит runtime consumers (дополнение)

- Проверена актуальная PR-версия `avic_core/ui/app.py`: в файле нет ссылок на `BacnetIpClient`, `BacnetDeviceInspector`, `BacnetIpNetworkConfig`, `DiscoveryPolicy` или `BacnetDeviceInspection`. Значит, три перенесённых UI/API операции (Discovery, Inspect, ручное чтение точек) больше не вызывают старый Python BACnet executor напрямую.
- `avic_core/network/__init__.py` всё ещё публично экспортирует `BacnetIpClient`, `BacnetDeviceInspector` и BACnet contracts; `avic_core/network/bacnet_ip.py` содержит реализацию Python UDP/BACnet клиента. Это пока совместимость/legacy API, а не доказательство отсутствия всех runtime consumers в проекте.
- Не удалять эти экспорты и реализацию на данном этапе: поиск по GitHub default-branch индексу показывает устаревшие результаты и не является доказательством текущей PR-ветки. Нужен полный branch-aware аудит всех модулей, entry points, background services и импортов. Python domain contracts/parsers сохранять, если они нужны для нормализации и совместимости.
- DEV303 аудит UI API завершён; глобальное удаление Python protocol execution ещё не принято.



## DEV303 — закрепление общей архитектуры драйверов

- Добавлен нормативный документ `docs/PROTOCOL_RUNTIME_ARCHITECTURE_RU.md`: C исполняет протоколы, Rust управляет C workers, Python остаётся AVIC Core/engineering. KNXnet/IP прямо закреплён как единственное Python protocol-engine исключение.
- В `DriverManagerService` добавлена явная документация языковой границы и запрета fallback.
- В каталоге драйверов KNX помечен как постоянное архитектурное исключение; XKNX допускается оценивать только как Python-библиотеку, не как повод переносить KNX в C/Rust.
- Сверка текущего DriverManager: BACnet Discovery/Inspector/Point adapter используют C Worker; Modbus TCP/RTU используют C/libmodbus Worker; MQTT использует Eclipse Paho C Worker; KNX использует Python `KnxTunnelingSession` + `KnxPointAdapter`.
- В каталоге BACnet/Modbus/MQTT отмечены только фактически заявленные read-only возможности; запланированные драйверы (например S7, OPC UA, LonWorks, M-Bus) не считаются готовыми до C Worker интеграции и приёмки.
- Важно: Rust Supervisor пока не подтверждён как владелец процессов. Текущие C workers ещё запускаются через Python NativeDriverWorker/DriverManager. Это следующий этап миграции, а не завершённая функция.

### Проверки DEV303 архитектуры
- Выполнена branch-aware инспекция `DriverManagerService`, `drivers/catalog.py`, `drivers/__init__.py`, `network/__init__.py`, `ui/app.py` и эксплуатационной документации.
- В `ui/app.py` прямые вызовы старого Python BACnet executor отсутствуют.
- Python BACnet implementation всё ещё экспортируется из `network` как legacy API; не удалять до аудита runtime consumers и завершения C acceptance.
- Кодовые изменения DEV303 и документация зафиксированы в Git. Локальные pytest/C/Rust сборки в этой сессии не выполнялись; новый CI для последних изменений ещё не подтверждён.


## DEV304 — SNMP закреплён в обязательной архитектуре (29.11.2026)

- SNMP v1/v2c/v3 явно добавлен в нормативную матрицу протокольных исполнителей как будущий C Worker.
- Уточнён обязательный профиль: read-only GET/GETNEXT/GETBULK/WALK, SNMPv3 authPriv, Trap/Inform receiver, MIB/OID Browser, Discovery и импорт OID в Point Manager.
- SNMP SET исключён из первого этапа; запись в оборудование потребует отдельного safety/security ADR.
- Секреты SNMPv3 должны передаваться из SecretStore по защищённому локальному контракту; запрещено размещать их в argv и логах.
- Каталог драйверов уточнён: SNMP остаётся PLANNED, не реализованным. Zabbix API/Connector явно исключён из текущего объёма.
- Проверка: branch-aware чтение архитектурного документа и каталога; тесты и CI не запускались. Реализация SNMP Worker не заявляется.


## DEV305 — диагностика Who-Is simulator и явная настройка broadcast port (29.11.2026)

### Причина предыдущего CI failure

Run №1153: Linux C Worker собрался, codec, IPC lifecycle/negative tests и sanitizer прошли. Но actual C Worker simulator acceptance остановился на Who-Is: bacserv Device Instance 123 не обнаружен (пустой список I-Am). Python 3.11/3.12/3.13 jobs на Linux/Windows прошли. Это реальный интеграционный блокер сетевого обмена, не ошибка компиляции.

### Изменения

- В start_stack() C Worker теперь явно задаёт BACNET_IP_BROADCAST_PORT из настроенного удалённого BACnet UDP port (w->port), отдельно от локального BACNET_IP_PORT (ephemeral port Worker). Это устраняет зависимость от неявного default broadcast port и делает endpoint-пару явной.
- Simulator integration явно передаёт BACNET_IP_BROADCAST_PORT=47808 в окружении Worker.
- При пустом Who-Is simulator test завершает bacserv и собирает его stdout/stderr вместе с выбранным интерфейсом, IPv4 и локальным портом Worker. Сбор диагностики не блокируется чтением stdout живого процесса.

### Проверки

Изменения C Worker и simulator script сохранены в commits 7fa1d94c19f303c3fd91667a5a863c29e075ca2a, eb79bd4f87a0013cf0cc69bb7fd973d31ef37c48, 32a5042c19971a63686ba55d14530578502bf75b. CI runs №1176/1177 созданы, но на момент записи ещё queued/pending. Исправление не объявляется подтверждённым: требуется actual simulator acceptance на Linux, Windows C build/IPC, Python matrix и sanitizers.

### Следующий шаг

Если Who-Is по-прежнему пустой, использовать сохранённый bacserv output и дополнить acceptance packet capture (UDP Who-Is broadcast и I-Am response), затем исправить конкретную причину интерфейса/адресации. Не ослаблять проверку до простого успешного запуска процесса и не считать BACnet Discovery готовым без реального I-Am.


### DEV305 — независимые CI линии

Workflow `.github/workflows/avic-core-ci.yml` переведён с глобальной блокировки всего репозитория на отдельную concurrency group для каждого PR (`pull_request.number`), без отмены активной матрицы. Это позволяет PR #32 (Rust Supervisor) и PR #33 (BACnet C Worker) проходить acceptance параллельно; изменения не меняют протоколы и не влияют на runtime. Новый PR #33 CI run №1179 создан для commit `7bd187049d9a1036dc73f242b9a9a588e1799eee`; после него workflow concurrency также обновлён в commit `acdd06ba2b3ebc294965f85ebcf8da9585ae4ac5`, поэтому требуется CI по текущему HEAD. Проверки ещё ожидаются.


## DEV306 — диагностика BACnet/IP simulator acceptance, 29.11.2026

Предыдущий реальный обмен C Worker с upstream `bacserv` завершился без обнаруженного I-Am. DEV305 уже разделил локальный UDP bind port и broadcast destination port через `BACNET_IP_PORT` и `BACNET_IP_BROADCAST_PORT`; pinned BACnet Stack revision поддерживает оба параметра независимо. Но пока нет успешного повторного acceptance, считать это исправлением нельзя.

Для следующего прогона добавлена диагностическая телеметрия:
- `BACNET_IP_DEBUG=1` для C Worker и `bacserv`;
- при отсутствии Device Instance 123 тест завершает оба процесса штатным terminate/kill fallback и собирает stderr C Worker и журнал bacserv;
- в ошибку включаются выбранный интерфейс/IP, локальный UDP port Worker, диагностические send/receive строки и вывод simulator.

Это диагностическое изменение, а не ослабление теста: успешный I-Am, ReadProperty ACK, Object_List и BACnet Error по-прежнему обязательны.

На момент записи CI run №1181 для исходного DEV305 commit остаётся в состоянии pending и ещё не создал jobs. Новый DEV306 commit запускает отдельный acceptance run; результат будет оцениваться только по фактическим Linux/Windows jobs и simulator output.


## DEV307 — negative IPC acceptance: stale generation, 29.11.2026

Добавлен отдельный негативный тест реального C Worker без запуска BACnet simulator:
1. Запускается новый процесс Worker.
2. Выполняется корректный initialize с generation=9.
3. Следующая команда отправляется с теми же installation/project/station/driver/worker IDs, но generation=8.
4. Worker обязан закрыть IPC с protocol error (exit code 3) и не выдавать ответ на stale frame.

Проверка напрямую подтверждает существующую проверку generation в C Worker и связывает её с монотонным generation primitive Rust Supervisor. Тест не подменяет проверку BACnet network exchange и выполняется отдельно от Who-Is/ReadProperty simulator acceptance.

**Статус:** тест написан, но ещё не исполнен в CI. Следующий run должен подтвердить фактический exit code и отсутствие ответа. Реальный BACnet simulator acceptance по-прежнему не подтверждён.


## DEV308 — replay protection acceptance, 29.11.2026

К DEV307 добавлен второй негативный сценарий на отдельном экземпляре C Worker:
- корректный initialize с inbound sequence=1;
- повторная команда configure также с sequence=1;
- ожидается отказ процесса с exit code 3 и отсутствие IPC-ответа.

Таким образом, acceptance проверяет две независимые границы IPC:
- stale process generation (generation=8 вместо активного 9);
- повтор/повторное воспроизведение sequence (sequence=1 после уже принятого sequence=1).

Оба сценария используют настоящий C Worker, не mock и не Python-реализацию. Они не требуют запуска BACnet simulator и не изменяют read-only границу протокола.

**Статус:** код тестов добавлен, CI run по текущей версии ожидает выполнения; pass пока не заявляется.


## DEV313 — защита IPC stdout от диагностики BACnet Stack

Дата: 29.11.2026

### Причина сбоя CI

- В CI run 46258643307 сборка BACnet C Worker под Linux завершилась на реальном simulator integration с ошибкой `invalid IPC response length 1112951875`.
- Значение заголовка `0x42564C43` соответствует ASCII `BVLC`: в поток stdout C Worker попали диагностические байты BACnet/IP stack, а stdout одновременно является бинарным length-prefixed IPC каналом AVIC.
- В тестовом окружении переменная `BACNET_IP_DEBUG=1` включалась и для bacserv, и для C Worker. Диагностика сервера полезна, но включение отладочного вывода upstream stack в Worker нарушает framing IPC.

### Исправление

- `BACNET_IP_DEBUG=1` оставлена только для bacserv.
- Для C Worker удалено включение stack debug. Добавлен комментарий, фиксирующий инвариант: stdout Worker зарезервирован исключительно для IPC; диагностический вывод не должен попадать в него.
- Отрицательные тесты stale generation и replay sequence уже прошли в том же CI run; теперь повторно проверяем полный simulator обмен Who-Is/I-Am, ReadProperty и Object_List.

### Статус

- Исправление отправлено в ветку PR #33 коммитом `f567ebdea705881d108a59f3938171e19772a356`.
- Требуется повторный полный CI. Исправление пока не считается подтверждённым.


## DEV319.4 — фактическая C acceptance read-only

- В actual BACnet C Worker simulator integration добавлен сценарий, который запускает собранный C executable, отправляет IPC `write`, требует `WRITE_DISABLED`, проверяет `get_status.write_supported=false`, затем выполняет штатный shutdown.
- Это не только проверка Python wrapper или FakeWorker: отказ проверяется на реальном C Worker process через framing IPC.
- При ошибке Worker не должен молча принять write и не должен завершаться/терять IPC после отказа.
- Linux/Windows build и simulator acceptance должны повторно пройти CI PR #33; аппаратные BACnet writes по-прежнему не добавляются.


## DEV319.5 — проверка BACnet Reliability при чтении точек

- `read_points` теперь читает свойство Reliability (103) и не выставляет `GOOD` при отсутствующем/неподдерживаемом свойстве или при значении, отличном от `no-fault-detected` (0).
- Существующие правила Status_Flags сохранены; неисправность Reliability понижает качество до `UNCERTAIN`.
- Добавлены тесты для отсутствующей и faulted Reliability; ожидается повторный полный CI PR #33.


## DEV319.5 — полный CI acceptance read-only

- CI run #1235 / ID 46274437949 завершился **success: 25/25 jobs** на commit `468347850d748452a5a08df174444f4b619e0dc0`.
- Успешны Linux/Windows BACnet C Worker native build, simulator integration, Python 3.11/3.12/3.13 Linux/Windows regression и остальные native C checks.
- Actual C Worker write-denial scenario прошёл: команда write отвергнута кодом WRITE_DISABLED, status подтвердил write_supported=false, shutdown завершился штатно.
- Это подтверждает simulator/CI read-only acceptance; физическое BACnet hardware acceptance остаётся отдельным шагом. PR остаётся Draft.


## DEV319.6 — общий deadline для BACnet inspection

- В BACnet C Worker Inspector добавлен общий `operation_timeout_seconds` для полного inspection и batch point read; default 120 s, maximum 900 s.
- `inspect()` возвращает явно неполный snapshot (`complete=false`, `timed_out=true`) при исчерпании срока, не продолжая опрос всех оставшихся объектов.
- В batch point read оставшиеся bindings получают `COMM_LOST` с причиной deadline; не выдаются как GOOD и не подменяются кэшированными значениями.
- Добавлены медленные FakeWorker regression tests и проверка валидации параметра.
- Новый полный Linux/Windows CI PR #33 обязателен; локальная проверка не заявляется.


## DEV319.7 — BACnet inspection snapshot quality regression

- Добавлены тесты, подтверждающие, что snapshot не получает good при faulted Reliability, отсутствующей Reliability или некорректных Status_Flags.
- Уточнены пользовательские критерии качества: GOOD требует корректного Present_Value, Status_Flags и Reliability = no-fault-detected.
- Изменения пока не проверены новым CI; acceptance ожидается на актуальном HEAD PR #33.
