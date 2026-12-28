# BACnet Navigator — перенос Niagara семантики в AVIC

## Источники и границы доказательств

Сохранены XML-текстовые извлечения модулей Niagara 4.7:

- `source-descriptors/bacnet-rt.xml` — Tridium 4.7.110.26;
- `source-descriptors/bacnet-ux.xml` — Tridium 4.7.110.32;
- `source-descriptors/bacnet-wb.xml` — Tridium 4.7.110.26;
- `source-descriptors/baja.xml` — Tridium 4.7.110.32;
- `source-descriptors/bajaui-wb.xml` — Tridium 4.7.110.32.

Это сохранённые UTF-8 XML-текстовые извлечения из предоставленных модульных XML-представлений. Их Git blob SHA идентифицируют именно сохранённые текстовые файлы, а не исходные JAR-байты. Сводка и контрольные SHA находятся в `niagara-module-descriptor-catalog.json`; привязки agent/on — в Rust embedded catalog `niagara_agent_bindings.json`.

## Подтверждённая BACnet-композиция

Navigator component types, восстановленные из модульных XML:

| Узел AVIC | Niagara component type | Подключённые agent/on registrations |
|---|---|---|
| BACnet Network | `bacnet:BacnetNetwork` | `BacnetDeviceManager`, `BacnetDeviceUxManager` |
| Devices folder | `bacnet:BacnetDeviceFolder` + `bacnet:BacnetConfigFolder` | Device Manager и Config Manager |
| Device | `bacnet:BacnetPointDeviceExt` + `bacnet:BacnetConfigDeviceExt` | Point Manager и Config Manager |
| Points folder | `bacnet:BacnetPointFolder` | Point Manager |

Agent/on registrations отображаются как источник и состав Niagara-компонента. Они **не являются** AVIC RBAC grants и не дают права выполнять команду. Исполняемые AVIC действия остаются за Rust manager/API boundary, проверкой полномочий, аудитом и Worker fencing.

## Каноническая структура дерева

Для BACnet-only network дерево проецируется так:

`Station → Networks → BACnetNetwork → Devices → Device → Points → Point`

- Generic Station `Network` остаётся в канонической Station-модели как транспортно-конфигурационный scope, но не создаёт лишний Navigator-узел для BACnet-only сети.
- Идентичность Network и Driver сохраняется в стабильном ID BACnetNetwork и в API route; данные не копируются и не создаётся вторая модель драйвера.
- `Devices` и `Points` — структурные папки.
- `Device` и `Point` остаются единственными каноническими Station-ресурсами.
- Для смешанной сети с не-BACnet driver generic Network остаётся для этих драйверов; BACnetNetwork проецируется отдельным sibling-узлом.

## Point Learn → Station Point

Используется существующий единый Point Manager pipeline, без второго Learn или второго point-binding store:

1. BACnet Worker выполняет paged Object_List Learn.
2. Rust проверяет согласованность страниц, worker identity и runtime generation.
3. Niagara PointLearn type choices вычисляются существующим `niagara_point_manager_parity` контрактом.
4. Перед импортом Rust заново читает Object_List и проверяет выбранный объект, свойство и ARRAY element на удалённом устройстве; браузерные результаты не считаются доказательством.
5. Read/Write доступ выдаётся только после проверки commandable Present_Value и успешного Priority_Array probe; неподтверждённая точка остаётся read-only.
6. Точки атомарно принимаются в Station через один `PhysicalPointAcceptanceBatch`; BACnet address хранится в `BacnetProxyExt`.
7. После сохранения HTML tree перечитывает Station и показывает те же Point IDs под Device/Points.

## Проверка переноса

Rust tree regression test проверяет BACnetNetwork без лишнего generic Network, Devices folder, Niagara component IDs и manager registrations; отдельные assertions проверяют Device/Points/Point nesting. Итоговый PASS фиксируется только после CI на точном HEAD canonical branch.
