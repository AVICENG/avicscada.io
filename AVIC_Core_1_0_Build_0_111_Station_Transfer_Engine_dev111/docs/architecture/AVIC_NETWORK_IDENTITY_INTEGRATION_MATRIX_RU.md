# AVIC — матрица интеграции общей идентификации сетевых устройств

Статус: DEV319 integration inventory. Матрица отделяет подтверждённые адаптеры от сетевых диагностик, которые не дают identity evidence.

## Нормативные правила

1. Любой сетевой поиск может передать полученные факты в общий `DeviceIdentityResolver`; resolver не является частью только BACnet.
2. Manufacturer, model, source и confidence хранятся независимо. Неизвестные поля остаются null / UNKNOWN.
3. Manufacturer, сообщённый устройством, и протокольный Vendor ID из локального registry — подтверждённые источники.
4. MAC OUI относится к сетевому интерфейсу. Без дополнительного подтверждения он не доказывает OEM контроллера и имеет только INFERRED.
5. Ping, DNS, TCP connect, subnet membership, IP и hostname сами по себе не доказывают manufacturer/model.
6. Нельзя выводить manufacturer/model по имени протокола, порту, IP-диапазону, hostname, BACnet Device Instance или внешнему виду устройства.

## Текущее покрытие

| Поток | Доступные факты | Статус | Правило |
|---|---|---|---|
| BACnet/IP Python discovery | Vendor ID, source IP/port; при Device read — Vendor_Name, Model_Name, Firmware_Revision, Object_Name | Resolver интегрирован | Vendor ID/name подтверждает manufacturer; model только из Model_Name |
| BACnet C Worker discovery | I-Am Vendor ID, Device Instance, IP/port; Python adapter вызывает resolver | Частичная интеграция | Синхронизировать полный per-field provenance payload; не подменять его aggregate confidence |
| Modbus TCP/RTU MEI 0x0E | VendorName (object 0), ProductCode (object 1), MajorMinorRevision (object 2); ModelName (object 5) только при поддержке соответствующего read code | Resolver интегрирован в DEV319 | VendorName — manufacturer; ProductCode хранится отдельно и никогда не подменяет model; model заполняется только из ModelName |
| ICMP Ping | Reachability, RTT, status | Не создаёт identity | Manufacturer/model остаются UNKNOWN без дополнительных протокольных данных |
| DNS / hostname | Имя и адрес разрешения | Не создаёт identity | Hostname — отдельное сетевое свойство |
| TCP diagnostics | Результат подключения, адрес и порт | Не создаёт identity | Порт и доступность не доказывают производителя |
| MAC / OUI | MAC и OUI при наличии локального registry | Resolver реализован, data pack отсутствует | Только inferred network-interface vendor; не OEM контроллера |
| OPC UA / MQTT / KNX / S7 и остальные потоки | Зависят от конкретных identity properties протокола | Не объявлены интегрированными DEV319 | Отдельные адаптеры после проверки реальных источников |

## Обязательный контракт адаптера

Каждый адаптер:
- передаёт protocol, vendor_id/vendor_name, model_name, device_type, firmware_revision и mac_address только если значение действительно получено;
- сохраняет source и evidence для каждого поля;
- использует протокольный namespace Vendor ID; BACnet ID не переносится в Modbus/OPC UA;
- не превращает Modbus ProductCode, BACnet Object_Name, DNS hostname или SNMP sysName в model без явного определения источника;
- сохраняет raw protocol identifiers для аудита;
- сериализует через `DeviceIdentity.to_dict()`, не вычисляет confidence вручную в каждом API;
- имеет contract tests для confirmed, inferred и unknown.

## Приёмка DEV319

- [x] Общий resolver, независимые manufacturer/model source и confidence.
- [x] BACnet/IP Python discovery/inspection.
- [x] Modbus MEI 0x0E identification.
- [x] Unknown при отсутствии evidence; пустой OUI registry не создаёт выдуманных производителей.
- [ ] BACnet C Worker: полный provenance payload в отдельной интеграционной правке.
- [ ] OUI: версионированный авторитетный источник и подпись пакета.
- [ ] Адаптеры остальных протоколов — по мере наличия подтверждённых identity properties.

DEV319 создаёт общий механизм, но не заявляет глобальное покрытие всех сетевых протоколов.


### DEV319.6 — Modbus ProductCode и ModelName

- Объект MEI 0x0E ID 1 (ProductCode) больше не записывается в поле model.
- ProductCode имеет отдельные product_code, product_code_source, product_code_confidence и evidence.
- Поле model остаётся UNKNOWN, пока устройство явно не предоставит ModelName (object ID 5) через поддерживаемый режим идентификации.
