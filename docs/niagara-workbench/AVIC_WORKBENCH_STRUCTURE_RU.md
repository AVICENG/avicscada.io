# AVIC Workbench — структурная спецификация интерфейса

Статус: **структура интерфейса; функциональная реализация ещё не начата**.

Основа: предоставленные архивы Niagara 4.7 (включая niagara.zip и tridium.zip), извлечённые module descriptors, Java/bytecode inventory и полная выгрузка дерева станции MoscowCity16. Эта выгрузка содержит 7 845 component entries и описывает конкретную станцию; она не превращается в жёстко зашитый шаблон для всех проектов.

## 1. Главное окно Workbench

    ┌──────────────────────────────────────────────────────────────────────────────┐
    │ AVIC  [File] [Edit] [View] [Tools] [Window] [Help]             RU/EN  Session │
    ├──────────────────────────────────────────────────────────────────────────────┤
    │ [Back] [Forward] [Up] [Refresh]  ORD / breadcrumb              Search        │
    ├───────────────────────┬──────────────────────────────────────────────────────┤
    │ LEFT DOCK             │ CENTRAL WORKSPACE                                    │
    │ [Navigator] [Palette] │ [Property Sheet] [Wire Sheet] [other view tabs]      │
    │ Navigator tree        │ Active view/editor for selected ORD                  │
    ├───────────────────────┴──────────────────────────────────────────────────────┤
    │ BOTTOM DOCK: [Console] [Validation] [Alarms] [Jobs] [Search Results]          │
    └──────────────────────────────────────────────────────────────────────────────┘

Правила компоновки:
- Белая рабочая поверхность; тонкие разделители и компактные строки, без карточного интерфейса.
- Тонкая оранжевая полоса AVIC в верхней части окна; фавикон/иконка AVIC в заголовке.
- Левый dock изменяет ширину перетаскиванием; Navigator и Palette — два самостоятельных дерева с независимым содержимым и состоянием.
- Центральная рабочая область вкладочная; вид определяется типом выбранного объекта и доступным Niagara-представлением.
- Нижний dock сворачивается/разворачивается и содержит Console, Validation, Alarms/Events, Jobs и результаты поиска.
- Постоянной правой панели нет. Свойства выбранного объекта открываются центральной вкладкой Property Sheet.
- Меню, toolbar, breadcrumb, контекстное меню и двойной щелчок работают как отдельные элементы Workbench.
- RU/EN — переключение локализации интерфейса, не отдельные страницы.

## 2. Navigator — дерево подключений и объектов

Navigator повторяет модель Niagara BNavRoot / BINavNode; это не список экранов и не каталог компонентов.

    Navigator
    └── NavRoot
        ├── Local Host
        │   ├── Platform Session
        │   └── Station Session
        │       └── Station
        │           ├── Services
        │           ├── Drivers
        │           ├── Config
        │           └── прочие реальные component children станции
        └── Remote Hosts (0..N)
            └── Sessions (0..N)
                ├── Platform Session
                └── Station Session
                    └── Station

- Hosts и Sessions появляются из фактических подключений/сессий; нельзя рисовать фиктивные удалённые хосты.
- Содержимое Station строится из фактической component-модели Rust Station, с Niagara ORD/идентичностью, типом, иконкой и дочерними узлами.
- Services и Drivers — реальные контейнеры модели. Состав и количество детей берутся из станции, не задаются одной демонстрационной конфигурацией.
- В раскрытом Drivers отображаются реальные Network → Device → Points/Extensions. В BACnet-проекте — только BACnet-сети/драйверы; Modbus остаётся отдельной реализацией/веткой и не подмешивается в BACnet.
- Узлы поддерживают lazy children, refresh, сохранение раскрытия по стабильной идентичности, selection, breadcrumb, контекстное меню и double-click open.
- Свойства не являются дочерними узлами, если Niagara-модель представляет их слотами/значениями объекта.

## 3. Palette — отдельное дерево компонентов

Palette не дублирует Navigator и не является вторым представлением Station.

    Palette
    ├── Modules
    │   ├── Baja / Core
    │   ├── Control
    │   ├── Drivers (доступные в данном продукте)
    │   ├── History
    │   ├── Schedules
    │   ├── Alarms
    │   ├── Graphics / PX
    │   └── другие установленные feature modules
    └── Component Types
        └── типы/компоненты выбранного module

- Источник категорий — реестр модулей/типов, построенный по Niagara module descriptors и AVIC Rust Component Registry.
- Отображаются только типы, реально зарегистрированные и доступные текущему пользователю/проекту.
- Palette имеет собственные поиск, категории, раскрытие и selection.
- Drag/drop в Station или Wire Sheet разрешается только после реализации и авторизации соответствующих Rust command API; до этого нельзя имитировать успешное создание компонентов.

## 4. Центральная рабочая область

Вкладки открываются по выбранному объекту/ORD и его зарегистрированным представлениям. Базовые типы представлений:
- Property Sheet — свойства/слоты выбранного компонента.
- Wire Sheet — граф связей и управляющих компонентов.
- PX / Graphics — графическая страница и SVG-сцена.
- Program — редактор/представление программного компонента, если тип поддерживает его.
- Schedule — календарное расписание.
- History — тренды и история.
- Alarm Console / Event view — события и аварии.
- Manager views — специализированные таблицы/менеджеры, например Device Manager и Point Manager для соответствующего драйвера.

Не показывать вкладку как рабочую, если для типа нет зарегистрированного представления. Не подменять отсутствующие backend API демонстрационными данными.

## 5. Нижняя панель

- Console — сообщения станции/инженерной сессии.
- Validation — ошибки структуры, компиляции и конфигурации.
- Alarms / Events — активные и исторические события с качеством/временем.
- Jobs — выполняемые и завершённые операции.
- Search Results — результаты поиска по текущему контексту.

Каждая вкладка показывает реальный источник данных либо явное состояние «сервис/API не подключён».

## 6. Объектная модель и визуальное поведение

Каждый Navigator node имеет стабильный node id/ORD, parent, component type, display name, icon key, child availability, permissions и revision. Значения свойств и live runtime — отдельные данные и не смешиваются с топологией дерева.

Поведение дерева сверяется с Niagara Workbench:
- раскрытие по требованию через children provider;
- обновление и обработка add/remove/rename/reorder/replace;
- selection и открытие по ORD;
- context menu формируется из типа объекта, доступных команд и прав;
- keyboard navigation и accessibility;
- защита от устаревших асинхронных ответов при смене проекта/сессии.

## 7. Технологические границы

- UI: HTML5, CSS, JavaScript без UI-фреймворка, если он не требуется уже существующей сборкой.
- Control plane, component model, registries, commands, validation и API: Rust.
- C — только существующий низкоуровневый BACnet worker; интерфейс не содержит протокольной логики.
- Python не используется ни в UI, ни в runtime, ни в тестах/сборке.
- UI не управляет процессами напрямую; все изменения проходят через авторизованные Rust API/commands.

## 8. Этапы реализации

1. Утвердить эту структурную карту и проверить её против Niagara source descriptors/bytecode и полной выгрузки станции.
2. Собрать статическую HTML-структуру окна и оба независимых дерева без фиктивной функциональности.
3. Подключить реальный Rust Navigator provider и session/ORD model.
4. Подключить Palette к Rust Component Registry.
5. Реализовать Property Sheet и открытие представлений.
6. Подключать менеджеры, команды, графику, schedules, history и alarms по фактическим API и Niagara contracts.
7. Проверить browser E2E, RU/EN, resize, keyboard, accessibility и интеграцию с Rust Host.

## Источники в репозитории и Library

- docs/niagara-workbench/source-descriptors/ — Niagara Baja/UI module descriptors.
- docs/niagara-workbench/niagara-module-descriptor-catalog.json — каталог модулей/типов.
- Library artifact Niagara_Station_Tree_MoscowCity16_full.md — полный объектный tree dump из tridium.zip и host/session outline из etc/navTree.xml.
- Library artifact module_inventory.csv и BACnet_extraction_report.md — модульный inventory и результаты извлечения.
