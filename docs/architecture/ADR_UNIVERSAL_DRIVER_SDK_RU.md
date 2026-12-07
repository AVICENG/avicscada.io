# ADR: Универсальный контракт драйверов AVIC (Rust Driver SDK v1)

- Статус: PROPOSED — требуется review и интеграционные тесты.
- Область: Rust Engineering Core, Rust Supervisor, C Protocol Workers, HTML5 Workbench.
- Цель: добавление нового протокола без переписывания ядра, дерева объектов, FBD, графики и эксплуатационных разделов.

## 1. Архитектурное решение

AVIC использует расширяемую модель драйверов с фиксированной границей:

HTML5 Workbench → Rust HTTP/Engineering API → Rust Engineering Core / Driver Registry / Supervisor → versioned IPC → C Protocol Worker → физическая сеть и устройство.

Браузер никогда не подключается к Worker напрямую. Worker не владеет инженерным деревом, FBD, тревогами, архивами, расписаниями, пользовательскими правами или deployment. Supervisor владеет процессами Worker и их поколениями. Rust Core владеет канонической конфигурацией и семантикой данных.

Добавление обычного протокола выполняется новым Worker и его manifest/adapter/test package. Оно не должно требовать изменения HTML Workbench, FBD runtime, Point Manager, Alarm/History/Schedule services или общего дерева.

## 2. Нормативная модель расширения

Каждый драйвер регистрируется как отдельный пакет с:
- стабильным `driver_id` (reverse-DNS namespace, например `org.avic.protocol.example`);
- `manifest_version` и `ipc_contract_version`;
- версией Worker и поддерживаемыми версиями SDK;
- идентификатором бинарного артефакта, платформой/архитектурой и контрольной суммой;
- протоколами и транспортами (например IP, TCP, UDP, serial, RS-485/MS-TP);
- типами поддерживаемых устройств и методами идентификации;
- capability declarations;
- схемами конфигурации и их версиями;
- поддерживаемыми операциями discovery, read, write, subscribe, diagnostics и time services — только если они реально реализованы;
- ограничениями, лимитами, требованиями к ресурсам и безопасными значениями по умолчанию.

Manifest — декларация возможностей, а не доказательство их работоспособности. Rust валидирует manifest, подпись/доверенный источник пакета, совместимость версий и разрешённые capabilities до запуска Worker.

## 3. Общий контракт данных

Все драйверы преобразуют протокольные данные в канонические типы AVIC:
- Device identity: configured identity отдельно от discovered/observed identity; неизвестные manufacturer/model/instance не угадываются;
- Point identity и ownership: Project, Station, Network, Driver, Device, Point;
- typed value: boolean, signed/unsigned integer, floating point, string, enum и поддерживаемые структурированные типы;
- engineering units и enum metadata;
- Quality, source timestamp, receive timestamp, freshness/stale state;
- read/write capability и command policy;
- protocol-specific metadata в namespaced extension bag, не меняющем общую семантику;
- диагностические события с correlation ID.

Нельзя смешивать инженерную конфигурацию с runtime telemetry. Обнаруженные устройства и точки сначала являются наблюдениями/кандидатами; импорт в каноническое дерево — отдельная подтверждаемая операция с проверкой идентичности и ownership.

## 4. Capability model и интерфейс

Rust Driver Registry предоставляет HTML Workbench типизированное описание доступных драйверов и их capabilities. Интерфейс строит общие поля и операции из схемы manifest, а специализированные протокольные настройки отображает через schema-driven forms или зарегистрированные UI extensions.

Нельзя зашивать перечень протоколов в общую логику Workbench. Протокольный UI extension изолирован и не получает прямого доступа к Runtime, IPC, секретам или командам. Общие страницы Network, Driver, Device, Point Manager, FBD, Graphics, Trends, Schedules, Alarms и Events остаются едиными.

Capability отсутствует — операция недоступна. Нельзя показывать фиктивные кнопки или объявлять поддержку по одному названию протокола.

## 5. IPC и жизненный цикл

- IPC — версионированный, ограниченный по размеру и типизированный контракт; неизвестные обязательные поля/версии отклоняются.
- Каждое сообщение включает correlation/request ID и контекст Station/Driver/Device/Point, где применимо.
- Supervisor запускает, останавливает, перезапускает и изолирует Worker; контролирует watchdog, timeout, graceful shutdown, restart budget и process fencing.
- Все события Worker привязаны к Worker Instance ID, Driver ID, Artifact ID и Generation/Epoch.
- Старые поколения не могут публиковать телеметрию или подтверждать команды после fencing.
- Supervisor остаётся control-plane owner и не становится горячим транзитным маршрутом телеметрии.
- Data Plane доставляет telemetry к Station Runtime через согласованный bounded channel/shared-memory/ring-buffer транспорт. Command path проходит через Rust Command Engine и политики OWN/LEASE/ARB/VALID/Generation/Quality/Interlock; Worker не обходит их.
- ACK/NACK протокола отделён от физического readback и конечного результата команды.

## 6. Безопасность и изоляция

- Worker запускается с минимальными правами и ограничениями ресурсов, отдельным рабочим каталогом и контролируемым доступом к сети/serial.
- Конфигурационные секреты выдаются через Rust SecretStore по scoped handle; секреты не попадают в manifest, логи, дерево или HTML.
- Разрешённые операции, transports, адресные диапазоны и write capabilities проверяются Rust policy.
- Пакеты и бинарные файлы проверяются по доверенному источнику, подписи/хэшу и совместимости платформы.
- Ошибка/зависание одного Worker не блокирует другие Worker и FBD Scheduler.
- На Windows и Linux должны быть проверены process containment и resource ceilings; платформенные механизмы фиксируются отдельной реализационной спецификацией.

## 7. Добавление нового драйвера

1. Создать пакет Worker по шаблону Driver SDK.
2. Реализовать manifest, конфигурационную схему и IPC endpoints.
3. Реализовать протокольный I/O и mapping в канонические Device/Point/Quality/Command types.
4. Добавить discovery/identity tests, включая неизвестные и конфликтующие идентификаторы.
5. Добавить contract conformance, malformed-message, timeout, restart, fencing и resource-limit tests.
6. Проверить Windows и Linux; для serial transports дополнительно проверить реальное оборудование или сертифицированный симулятор.
7. Собрать и подписать пакет, зарегистрировать его в каталоге.
8. Проверить, что Workbench показывает только объявленные и реально поддержанные capabilities, а импорт создаёт канонические объекты без дубликатов.
9. Выполнить end-to-end путь: Worker → Rust Runtime → Tree/Point Manager → FBD/Graphics/History/Alarms; отдельно проверить безопасный command path.
10. Выпустить пакет без изменений общего UI/Core, если контракт и общие типы достаточны.

## 8. Совместимость и расширение контракта

- SemVer применяется к SDK, manifest и IPC schema.
- Минорное расширение допускает только обратно совместимые optional fields/capabilities.
- Несовместимое изменение требует новой major-версии и явной политики совместимости.
- Rust Core поддерживает ограниченный набор версий SDK и отклоняет несовместимые Worker до активации.
- Протокольные особенности хранятся в namespaced metadata/config schemas; они не проникают в общую модель как ad-hoc поля.
- Если новому протоколу действительно нужна новая общая семантика (новый тип данных, модель безопасности или командная гарантия), сначала проектируется и версионируется расширение Core contract. Это осознанное расширение платформы, а не скрытая переделка под один драйвер.

## 9. Deployment и rollback

Worker package, manifest, config schema и Station artifacts привязываются к Artifact ID и Generation. Новая версия проходит stage/validate/readiness до activate. При ошибке выполняется rollback к Last-Known-Good; старое поколение остаётся fenced от публикации и команд. Обновление драйвера не должно менять FBD bindings или point identity без явной миграции и diff/approval.

## 10. Обязательная матрица conformance

- Manifest/schema validation и version negotiation.
- Unknown capability/unknown protocol rejection.
- Identity confidence: no guessed vendor/model/device IDs.
- Duplicate discovery, re-discovery, import idempotency и ownership isolation.
- Typed values, units, enum, quality, timestamps и stale transitions.
- Read-only vs write capability enforcement.
- Command lease/ownership/arbitration/interlock/fencing и readback separation.
- IPC bounds, malformed frames, timeout, backpressure и crash recovery.
- Worker isolation: one worker failure does not stop another worker or station scheduler.
- Windows/Linux build, start, stop, restart, resource limits and packaging.
- Stage/activate/rollback и generation fencing.
- UI schema rendering, unavailable states, RBAC, audit и отсутствие fake status.

## 11. Языковая политика

Протокольные I/O Workers реализуются на C в соответствии с действующей ADR языковой политикой репозитория. Rust остаётся владельцем Supervisor, Registry, IPC orchestration, Engineering Core, Station Runtime и Command Engine. HTML/CSS/JavaScript — клиентский Engineering Workbench. Python не является runtime, backend, worker host или fallback.

Любое исключение из C Worker policy требует отдельного ADR, а не локального обхода.

## 12. Статус реализации

Этот документ фиксирует целевой контракт и критерии приёмки. Он сам по себе не означает, что Driver SDK, Registry, schema-driven forms, package signing, conformance harness или все перечисленные тесты уже реализованы. Каждый пункт получает отдельные SPECIFIED / IMPLEMENTED / TESTED / ACCEPTED статусы в соответствующих PR и CI. До выполнения conformance matrix добавление драйвера нельзя считать полностью автоматизированным.
