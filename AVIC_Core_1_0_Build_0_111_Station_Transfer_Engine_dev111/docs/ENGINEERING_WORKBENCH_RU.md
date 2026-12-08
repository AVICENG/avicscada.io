# AVIC Engineering Workbench — целевая спецификация

**Эталон полноты инженерной модели:** Niagara 5.  
**Реализация интерфейса:** HTML / CSS / JavaScript.  
**Владение моделью и сервисами:** Rust Engineering Core.

## Оболочка

- Верхнее меню и панель команд.
- Левая навигационная полоса с переключаемым деревом проекта и палитрой.
- Центральная общая рабочая область с вкладками и несколькими представлениями одного объекта.
- Нижний Inspector / Property Sheet.
- Разделители панелей с изменением размеров мышью и сохранением layout.
- RU/EN локализация без дублирования инженерной модели.
- Чистая светлая тема, серое выделение, тонкая типографика, цветные статусы и иконки.
- Контекстное меню правой кнопкой и меню действий для каждого поддерживаемого узла дерева.

## Единое дерево

Project → Station → Network → Driver / Protocol Channel → Controller / Device → Points.

Узел и все его представления используют один canonical object ID. Live value, quality и timestamp отображаются из Station Runtime и не являются локально выдуманными UI значениями.

## Общая рабочая модель

Graphics, Web Pages, FBD/Wiresheet, Scheduler, Alarm/Event Console, History/Trends, Point Manager, Network Manager и Security используют общий Document Host:
- единые вкладки и navigation history;
- единый unsaved-state, autosave/recovery и revision control;
- общие selection, property inspector и command palette;
- typed object bindings и единые server-side permissions;
- audit/correlation для изменяющих действий.

## Связь с ядром

Workbench обращается к Rust API через аутентифицированный gateway. Он не владеет runtime state, не запускает C Worker и не отправляет физические команды напрямую. Все команды проходят Rust Command Ownership и проверки Authority/Lease, Priority Arbitration/Fencing, Generation, Quality и Interlock.

## Безопасность

- Server-side RBAC на уровне объектов и действий.
- Защищённые сессии, CSRF/origin controls и аудит.
- Секреты вводятся через защищённые поля и сохраняются только в SecretStore.
- Никаких скрытых master/developer backdoors.
- Read-only discovery до явного подтверждения назначения и владения объектом.

## Критерии приёмки

Каждый видимый пункт меню, контекстное действие, редактор и переход должен иметь работающий путь, проверяемый результат, ошибочное состояние и тест. Пустые кнопки и фиктивные данные запрещены. Реализация должна быть проверена на Windows и поддерживаемых Linux targets. Наличие HTML-макета не означает готовность сервиса.
