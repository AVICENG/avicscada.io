# AVIC Core — целевая архитектура

**Статус:** архитектурная спецификация. Исторические реализации DEV47–DEV49 не являются текущей исполнительной платформой.

## Базовая позиция

AVIC — инженерная платформа с единой канонической моделью Project / Station / Network / Device / Point / FBD / Graphic / Web Page. Интерфейс, инженерная логика, исполнение, драйверы и deployment имеют явные границы владения.

## Целевые компоненты

1. **HTML/CSS/JavaScript Engineering Workbench** — дерево проекта, вкладки, единая рабочая область, инспектор, RU/EN, редакторы и пользовательские действия через защищённый API.
2. **Rust Engineering Core** — каноническая модель, типизированные контракты, Repository, валидация, FBD type system/compiler, зависимости и сборка Station Artifact.
3. **Rust Supervisor** — единственный владелец жизненного цикла C Protocol Workers: запуск, остановка, watchdog, heartbeat, fencing, restart и recovery.
4. **Rust Station Runtime** — исполнение FBD IR, циклы, Point/Signal Runtime, quality, timestamps, stateful blocks и локальный Command Ownership.
5. **C Protocol Workers** — протокольный ввод/вывод и device discovery в рамках версионируемого двунаправленного Worker Data/Control IPC.
6. **Изолированные сервисы** — Historian, Alarm/Event Journal, Notification, Web/API и analytics как асинхронные потребители событий с ограниченными очередями и backpressure.

## Границы и владение

- Workbench не является владельцем runtime state и не обращается к Workers напрямую.
- Supervisor владеет процессами, но не маршрутизирует горячий поток телеметрии.
- C Workers не исполняют FBD и не принимают команды из пользовательского интерфейса в обход Station Runtime.
- Station Runtime — единственный владелец FBD execution и локального арбитража физических команд.
- Historian, alarms, notifications и Web/API не блокируют критический цикл управления.
- Control Plane, Worker Data/Control Plane и межстанционный Station Protocol имеют отдельные контракты.

## Команды и безопасность

Все источники команд проходят через Rust Command Ownership. Проверки Authority/Lease, Priority Arbitration/Fencing, Generation, Quality и Interlock выполняются до отправки команды Worker. ACK/NACK подтверждает результат протокольной транзакции, но не физическое состояние. Readback проверяется отдельно через Point/Signal Runtime.

Команды имеют correlation/idempotency, generation и ограниченный deadline/TTL. Прямые обходы Command Engine запрещены. Секреты хранятся в защищённом SecretStore; права и действия аудируются. Синхронизация часов полевых устройств возможна только при явном разрешении.

## Scheduler и FBD

Scheduler хранит расписание как инженерное намерение и инициирует действия через Command Ownership. Он не владеет физическим выходом и не обращается напрямую к протокольным write path.

FBD-проект хранится внутри Station project. Rust Engineering Core валидирует и компилирует граф в Canonical FBD IR; Rust Station Runtime исполняет его на SCADA workstation и на целевых контроллерах класса JACE.

## Deployment

Station Artifact имеет Manifest, schema version, Artifact ID, Generation, digest, зависимости и проверяемую целостность/подпись. Публикация: Prepare → Validate → Stage → Activate → Confirm либо Rollback. Hot Reload выполняется атомарно на безопасной границе цикла с миграцией только совместимого состояния и fencing старого поколения.

## Состояние реализации

Наличие исторических документов, API-описаний, UI-макетов или прежних тестовых отчётов не подтверждает наличие работающей реализации. Каждый сервис получает статус только после проверки исходного кода, сборки, unit/integration/fault-injection тестов и acceptance на целевых ОС. Непроверенные функции обозначаются как planned или partial.

## Niagara 5 как эталон

Инженерная модель, дерево, редакторы, страницы, FBD, alarms, history, scheduler, commissioning и deployment сверяются с Niagara 5. Сравнение означает проверку полноты поведения и границ ответственности, а не утверждение о паритете до завершения acceptance.
