# Niagara descriptor catalog — structured extraction

Дата извлечения: 2026-12-13. Источник: пять XML-дескрипторов, ранее загруженных пользователем и сохранённых без изменения тела документа в `source-descriptors/`.

Машиночитаемый полный инвентарь: [niagara-module-descriptor-catalog.json](./niagara-module-descriptor-catalog.json). Он содержит исходные metadata, ordered dependencies, moduleParts, каждый type (name/class), agent `on` mappings, permission profile counts, NRE installation requirements, Git blob SHA и source parser status.

## Извлечённое покрытие

| Descriptor | Profile | Dependencies | Types | Agent mappings | Permission profiles | Java permissions |
|---|---|---:|---:|---:|---:|---:|
| `bacnet-rt` | rt | 21 | 312 | 29 | 3 | 27 |
| `bacnet-ux` | ux | 30 | 44 | 45 | 3 | 15 |
| `bacnet-wb` | wb | 52 | 41 | 37 | 3 | 16 |
| `baja` | rt | 0 module edges | 309 | 16 | 3 | 67 |
| `bajaui-wb` | wb | 7 | 161 | 4 | 3 | 22 |

### Что это говорит о структуре Niagara

- **`bacnet-rt`** — runtime foundation BACnet. В его descriptor есть 312 типов и 29 agent mappings; он объявляет `bacnet-wb` и `bacnet-ux` как `moduleParts`. Это отдельные module-part relationships, не dependency edges.
- **`bacnet-ux`** — UX/editor integration: 44 типа, 45 agent mappings. Включает web editors, driver UX, BACnet runtime и графические/табличные UI-зависимости.
- **`bacnet-wb`** — Workbench tooling: 41 тип, 37 agent mappings. Содержит менеджеры конфигурации устройств, обучения точек, экспорта, FE editors и связи с Workbench, wiresheet, PX, history, schedule, graphics.
- **`baja`** — базовая модель Niagara: 309 типов, включая component system, authentication, categories, files, tables, status, agents and core system types. Отдельно от обычных module dependency edges требует `nre-core-*` версии `4.7.110.32` через installation NRE declaration.
- **`bajaui-wb`** — Workbench UI framework: 161 тип, включая widgets, menus, bindings, shapes, tables, file/tree views and UI controls.

## Исходные данные и исключения

- Все пять source XML находятся в `source-descriptors/`; каталог фиксирует Git blob SHA каждого файла.
- **`baja` source XML содержит некорректное значение атрибута**: `name="<<ALL FILES>>"` в `java.io.FilePermission` внутри workbench permission profile. Это не исправлялось в исходнике. Каталог извлечён recovery parser; validator отдельно разрешает только это задокументированное исключение и сверяет извлечённые типы/permissions/installation requirements.
- `baja` показывает ноль обычных `<dependency name=...>` рёбер, но имеет отдельное NRE installation requirement. Не смешивать эти два вида зависимости.
- Счётчики описывают содержимое Niagara XML, **не процент реализации AVIC**. XML, типы, agent mappings и permission descriptors — reference evidence; они не доказывают наличие эквивалентного AVIC кода или тестов.

## Использование в AVIC

1. Сопоставлять Niagara types с AVIC domain types / UI editors / runtime services отдельно, не переносить Java-классы буквально.
2. Сопоставлять agent mappings с AVIC registration/dispatch contracts; требовать explicit owner и tests.
3. Сопоставлять permission profiles с AVIC RBAC capabilities; не копировать широкие Java permissions как продуктовые роли.
4. Сохранять различие между runtime, UX и Workbench профилями при проектировании HTML5 Workbench.
5. Проверять moduleParts как отдельные packaging/install relationships, а не как runtime dependencies.
