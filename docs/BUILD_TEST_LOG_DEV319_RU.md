# Журнал сборки DEV319 — общая идентификация сетевых устройств

Дата: 29.11.2026

## Изменения
- Исправлена семантика VendorRegistry([]): пустой реестр больше не включает скрытую запись Trend по умолчанию.
- Добавлены OuiRecord и OuiRegistry с проверкой 24/28/36-bit prefix, longest-prefix match и запретом конфликтующих перезаписей.
- DeviceIdentity теперь хранит confidence производителя и модели раздельно.
- OUI может дать только INFERRED manufacturer; если протокольная идентичность подтверждена, OUI сохраняется отдельно как network_interface_vendor.
- Модель заполняется только из явно переданного model_name.
- Добавлены тесты для пустого реестра, независимых confidence, OUI inference, precedence, longest-prefix match, conflict и invalid MAC.
- Экспортированы типы OUI из avic_core.network.

## Ограничения
- Default OUI database намеренно пустая; authoritative OUI data source / signed vendor pack ещё не подключён.
- Общий resolver подключён к Python BACnet/IP discovery/inspection и Modbus MEI 0x0E Identify API. BACnet C Worker branch также использует resolver, но ещё требует синхронизации payload contract. MQTT, OPC UA и дополнительные network inventory sources пока не интегрированы.
- Локальный Python test run в текущей среде не выполнялся; требуется CI.

## Статус
**IN PROGRESS / CI PENDING**. Не является завершённой интеграцией manufacturer identity по всем протоколам.

## DEV319.1 — строгая валидация MAC/OUI

- Нормализатор больше не удаляет произвольные не-hex символы, маскируя повреждённый MAC/OUI как валидный префикс.
- Разрешены только явные разделители `:`, `-`, `.`; все остальные символы отклоняются.
- Добавлены тесты на невалидный OUI prefix и MAC с посторонними символами.
- CI повторно обязателен.


## DEV319.2 — публикация provenance в API

- Добавлен JSON-safe DeviceIdentity.to_dict(): manufacturer/model source, confidence по каждому полю и evidence list.
- BACnet Discovery, BACnet Inspect и Modbus MEI Identify теперь возвращают раздельные manufacturer_confidence/model_confidence и identity_evidence.
- BACnet discovery API test проверяет подтверждённый Vendor ID 91 и неизвестную модель; Modbus identify API test проверяет manufacturer/model/firmware provenance.
- Локальный test run не выполнялся; требуется CI.


DEV319.2 test fixture correction: ModbusReadInput is shared by read/identify routes and requires address. The Modbus identify API test now supplies address=0, count=1, function=3 so it reaches the identity endpoint rather than failing Pydantic validation.


## DEV319.3 — точные aliases протокольных семейств

- Убрана общая обрезка строки protocol по дефису: она могла ошибочно превратить OPC-UA в OPC и потерять namespace Vendor ID.
- Добавлена явная таблица aliases только для BACnet/IP, Modbus TCP и Modbus RTU; остальные protocol IDs сохраняются без изменений.
- Добавлен регрессионный тест на OPC-UA и Modbus aliases.


## DEV319.3 — usage documentation

- Добавлен пример создания VendorRegistry/OuiRegistry и вызова DeviceIdentityResolver.
- Документирован JSON-safe DeviceIdentity.to_dict() и API consumers.


## DEV319.3 — матрица интеграции общей идентификации

- Добавлена русская матрица источников manufacturer/model и фактического покрытия адаптеров.
- Ping, DNS и TCP diagnostics отделены от identity: reachability, hostname и port не являются manufacturer evidence.
- BACnet C Worker отмечен как частичная интеграция: требуется полный per-field provenance payload; aggregate confidence недостаточен.
- Modbus MEI описан через стандартные identification objects; ProductCode не становится model без явного source.
- Отдельно зафиксированы OUI source/signature и незакрытые protocol adapters. DEV319 не объявляется глобальным покрытием.


## DEV319.4 — безопасная OUI-атрибуция MAC

- Найден риск: текущая OUI lookup принимала любой 48-bit MAC, включая locally administered и multicast/group адреса. Для таких адресов глобальная OUI attribution некорректна.
- OUI resolver теперь допускает только globally administered unicast MAC (I/G=0 и U/L=0 в первом octet). Локальные и multicast MAC остаются обычным MAC evidence, но не порождают manufacturer/network-interface vendor.
- Добавлены positive/negative tests: global unicast разрешается; locally administered и multicast не дают vendor inference.
- Это не меняет protocol Vendor ID precedence и не создаёт новые OUI records. Требуется повторный CI PR #34; hardware identity acceptance отдельно.


## DEV319.5 — удалено синтетическое поле Modbus device_type

- В API /api/network/modbus/identify обнаружено, что в resolver передавался константный device_type=Modbus device, которого устройство не сообщало.
- Это создавало ложное CONFIRMED evidence и aggregate confidence=confirmed даже при пустом MEI ответе и неизвестных manufacturer/model.
- Константа удалена. Device type теперь UNKNOWN, пока адаптер не получит реальное подтверждённое поле от устройства.
- Добавлен API regression test: пустой MEI object map возвращает manufacturer/model null, per-field confidence UNKNOWN и пустой evidence list.
- Требуется CI на новом HEAD; никаких предположений о производителе/модели по самому факту Modbus TCP не делается.


## DEV319.5 — OUI не подменяет производителя устройства

- Исправлено: совпадение IEEE OUI больше не присваивает имя производителя сетевого интерфейса полю производителя контроллера.
- OUI формирует только `network_interface_vendor` со статусом `INFERRED`; manufacturer и его confidence остаются UNKNOWN без независимого подтверждения от протокола/устройства.
- Добавлены/изменены регрессионные тесты на оба случая.
- CI PR #34 для новой ревизии должен подтвердить Python 3.11–3.13 на Linux и Windows; до результата статус проверки — ожидается.


## DEV319.6 — Modbus ProductCode не является Model

- Исправлена семантика Modbus MEI 0x0E Basic Device Identification: object 1 ProductCode больше не подменяет поле model.
- ProductCode добавлен как самостоятельное поле DeviceIdentity с source/confidence и отдельным evidence.
- Modbus API теперь возвращает model=null / UNKNOWN, если ModelName object 5 не был прочитан; ProductCode доступен отдельно.
- Обновлены API/resolver regression tests и русские документы интеграционной матрицы/идентификации.
- Требуется новый полный CI PR #34; до завершения не заявлять тесты пройденными.

## DEV319.10 — стабилизация Windows timeout regression

- Windows Python 3.12 CI выявил единственный сбой в тесте `test_rust_worker_timeout_terminates_unresponsive_process`: слишком короткий общий timeout 0.2 s истекал во время запуска Python worker, до initialize handshake.
- Тест теперь оставляет 1.5 s на запуск/initialize, но worker намеренно задерживает read на 3 s. Поэтому проверка по-прежнему подтверждает timeout и завершение зависшего процесса, не подменяя production timeout.
- Предыдущий прогон: Windows Python 3.12 — 31 575 passed, 1 failed, 22 skipped. Ошибка локализована в тестовом временном бюджете; повторный CI обязателен.
