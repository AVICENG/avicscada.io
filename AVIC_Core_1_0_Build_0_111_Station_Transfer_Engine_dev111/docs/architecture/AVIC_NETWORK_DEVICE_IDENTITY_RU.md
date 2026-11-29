# AVIC — общая идентификация производителя и модели сетевых устройств

Статус: DEV319, общая библиотека идентификации. Наличие сервиса не означает, что все протоколы уже передают ему свои результаты.

## Принцип

Идентификация — общая сетевая функция, а не часть BACnet Discovery. Её вызывают сетевые обнаружения и инспекторы любых протоколов после получения подтверждённых данных.

Поля производителя, модели и источники доказательств хранятся отдельно. Неизвестные значения остаются пустыми; модель никогда не выводится из производителя, семейства или MAC.

## Источники

1. **Имя производителя, возвращённое устройством** — manufacturer_confidence=CONFIRMED, source protocol.vendor_name.
2. **Протокольный Vendor ID**, сопоставленный с локальным авторитетным реестром — CONFIRMED, source protocol.vendor_id:id. Реестр протокол-специфичный: BACnet Vendor ID не переиспользуется как Modbus ID.
3. **MAC OUI** — только если соответствующий префикс явно внесён в OuiRegistry из проверенного источника. Это INFERRED: OUI часто идентифицирует производителя сетевого интерфейса, а не OEM всего контроллера.
4. **Модель** — только явное свойство устройства (model_name), CONFIRMED; никакого угадывания по Vendor ID или OUI.

Если одновременно есть протокольная идентичность и OUI, manufacturer определяется по протокольному источнику, а OUI остаётся отдельным network_interface_vendor evidence. Если протокольных сведений нет, OUI может заполнить manufacturer только с уровнем INFERRED и явным source.

## API

- VendorRegistry: протокол + идентификатор → производитель.
- OuiRegistry: 24/28/36-bit MAC prefix → сетевой vendor + source.
- DeviceIdentityResolver.resolve(...): собирает DeviceIdentity с manufacturer_confidence, model_confidence, manufacturer_source, model_source и полным списком IdentityEvidence.

Пустой VendorRegistry([]) остаётся пустым. Конфликтующие записи не перезаписываются молча. OUI registry по умолчанию пустой: проект не включает выдуманную базу OUI.

## Текущее покрытие интеграции

В DEV319 общий resolver улучшен как библиотечный контракт. Он используется Python BACnet/IP discovery/inspection и Modbus MEI 0x0E identification. BACnet C Worker discovery из отдельной ветки также использует resolver, но ещё требует интеграции с этим обновлённым payload contract. Подключение MQTT, OPC UA, ping/MAC inventory и других сетевых discovery flows должно выполняться отдельными адаптерами; DEV319 не объявляет эти интеграции завершёнными.

## Безопасность данных

Не использовать MAC OUI как доказательство модели или как безусловное доказательство производителя контроллера. Не подменять неизвестные поля эвристическими значениями. Сохранять исходные source/confidence для аудита.
## Пример использования

```python
from avic_core.network.identity import (
    DeviceIdentityResolver,
    OuiRecord,
    OuiRegistry,
    VendorRegistry,
)

resolver = DeviceIdentityResolver(
    registry=VendorRegistry(),
    oui_registry=OuiRegistry([
        OuiRecord("Network Interface Vendor", "001A2B", "approved-oui-pack-v1"),
    ]),
)
identity = resolver.resolve(
    protocol="modbus/tcp",
    vendor_name="Controller Manufacturer",
    model_name="Controller Model",
    mac_address="00:1A:2B:03:05:B2",
)
api_payload = identity.to_dict()
```

Метод to_dict() формирует JSON-safe snapshot с отдельными source/confidence для производителя и модели, а также полным evidence list. Этот контракт используется BACnet Discovery/Inspect и Modbus MEI Identify API.

## Уточнение DEV319.5 — OUI не является производителем контроллера

- IEEE OUI используется только для поля `network_interface_vendor` с уровнем достоверности `INFERRED`.
- OUI никогда не заполняет `manufacturer`, `manufacturer_source` или `manufacturer_confidence`.
- Если протокольные сведения и свойства устройства отсутствуют, производитель контроллера остаётся `UNKNOWN`, даже когда сетевой интерфейс сопоставлен с OUI.
- Это предотвращает ложное отнесение контроллера к OEM сетевого адаптера.
- Регрессионные тесты проверяют как неизвестного производителя устройства, так и сохранение отдельного свидетельства о производителе сетевого интерфейса.


## Modbus MEI 0x0E: ProductCode отдельно от ModelName

- Object ID 0 VendorName используется как manufacturer.
- Object ID 1 ProductCode сохраняется как product_code; он не считается моделью контроллера.
- Object ID 2 MajorMinorRevision сохраняется как firmware revision.
- Поле model заполняется только при явном чтении ModelName (Object ID 5) в режиме идентификации, который его поддерживает. Иначе model=null / confidence UNKNOWN.
