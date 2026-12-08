# AVIC — обязательная программа следующего этапа

**Статус:** целевая программа разработки. Исторические номера сборок и прежние тестовые отчёты не являются критерием текущей готовности.

## Приоритет 1 — промышленное Rust-ядро

1. Rust Supervisor: единоличное владение жизненным циклом C Workers, Windows/Linux process control, watchdog, heartbeat, stop acknowledgement, fencing и recovery.
2. Worker Data/Control IPC: единый двунаправленный контракт телеметрии, команд, ACK/NACK, readback и generation.
3. Rust Station Runtime: циклическое исполнение Canonical FBD IR, Point/Signal Runtime, quality, timestamps, state migration и безопасное поведение при отказах.
4. Rust Command Ownership: Authority/Lease, Priority Arbitration/Fencing, Generation, Quality, Interlock, ограниченные очереди, idempotency и отдельный readback.
5. Station Artifact: manifest, schema version, digest/signature, dependency manifest и staged activation.

## Приоритет 2 — единая инженерная модель

1. Канонические связи Project / Station / Network / Driver / Controller / Point / Graphics / FBD / Alarm / History / Schedule.
2. Автоматическая регистрация и проверка зависимостей при создании/изменении bindings.
3. Point Database Manager: selectors использования, критерии, сохранённые запросы, backup-before-delete, audit и restore.
4. Runtime acquisition → History/Event streams с каноническими quality transitions.
5. Единая модель прав и свойств для всех инженерных редакторов.

## Приоритет 3 — HTML/JavaScript Workbench в стиле Niagara 5

1. Общая оболочка: верхнее меню, расширяемое левое дерево, одна рабочая область, вкладки и нижний inspector.
2. RU/EN, изменение размеров панелей мышью, сохранение layout и доступная навигация.
3. Контекстное меню для каждого узла дерева и все действия с проверяемыми результатами.
4. Graphics/PX Editor: размеры и фон страницы, статический текст/изображения, динамические значения, анимация, slider/buttons, page links, history graph, scheduler widgets.
5. FBD/Wiresheet Editor: типизированные блоки, связи, валидация, compiler diagnostics и bindings.
6. Сервисы Workbench: Users/Security, Networks, Drivers, Point Manager, Scheduler, Alarm/Event Console, History/Trends, Notifications, Time Manager, Web Pages и SVG Library.

## Приоритет 4 — эксплуатация и безопасность

- Electronic Signature: reason sets, secured zones/points, single/dual approval и неизменяемые signed records.
- Users/Categories/Roles, session management и server-side object RBAC.
- Backup/Restore, backup verification, Station Transfer и crash recovery.
- Driver/Module Manager: metadata, dependencies, signature policy и разделение runtime/workbench/docs.
- Time Manager: NTP monitoring и явная авторизация BACnet time-sync.
- Наблюдаемость: метрики задержек, потерь, очередей, generation, watchdog и причин деградации.

## Критерии готовности

- Компонент не получает статус implemented без кода, persistence (если нужна), authorization, документации и acceptance tests.
- Все области Workbench используют единые object IDs и общую модель properties/bindings.
- Ни одна команда не обходит Rust Command Ownership и equipment interlocks.
- Проверяются Windows и Linux там, где заявлена кроссплатформенность.
- Acceptance покрывает реальные пользовательские сценарии каждого видимого редактора и сервиса.
- Результаты сборки и тестов публикуются с точными командами, результатами и ограничениями; непроверенное обозначается partial или planned.
