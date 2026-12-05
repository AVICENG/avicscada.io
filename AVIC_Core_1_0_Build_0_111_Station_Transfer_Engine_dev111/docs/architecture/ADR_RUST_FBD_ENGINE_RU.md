# AVIC Core — нормативная архитектура Rust FBD Engine

Дата: 04.12.2026  
Статус: **утверждённое целевое архитектурное решение; реализация поэтапная**  
Область: AVIC Core 1.0, Engineering Core, Station Artifacts, Rust Station Runtime, HTML5 FBD Workbench.

## 1. Решение

FBD является частью канонической инженерной модели AVIC и исполняется исключительно в Rust Station Runtime. Python не является целевым владельцем FBD type system, compiler, scheduler или block execution. HTML5/JavaScript Workbench отвечает за визуальное редактирование и взаимодействует с Rust Engineering API.

Целевой pipeline:

`HTML5 FBD Editor → Rust Engineering API → Canonical FBD Model → Validator / Type Checker → Compiler / IR → Station Artifact → Rust Station Runtime → FBD Scheduler`

Runtime вычисляет графы из активированного, проверенного и fenced Station Artifact. Редакторская модель сама по себе не является исполняемым артефактом.

## 2. Владение и границы

### Rust Engineering Core
- каноническая схема проекта, страниц, блоков, портов, связей, параметров и библиотечных типов;
- версионирование модели, миграции схемы и стабильные идентификаторы;
- проверка типов, направлений портов, кардинальности связей, циклов и зависимостей;
- детерминированная компиляция в версионированный FBD IR;
- сборка и проверка Station Artifact, provenance, digest и совместимости runtime ABI.

### Rust Station Runtime
- единственный production executor FBD;
- планирование вычислений и управление execution domains;
- Point/Signal Runtime и согласованная публикация выходов блоков;
- качество, timestamp, sequence, Generation и Artifact ID;
- bounded execution budgets, deadlines, watchdog и fault isolation;
- маршрутизация команд только через существующий Command Gateway / Command Ownership.

### HTML5 / JavaScript Workbench
- графическое размещение блоков и соединений, параметры, страницы, поиск и инспекция;
- локальные UX-операции undo/redo и редактирование черновика;
- вызовы versioned Rust Engineering API;
- отображение compile diagnostics, runtime state и online values.

Workbench не вычисляет production значения блоков и не может публиковать физические команды напрямую.

### Python
Python остаётся только временным migration/compatibility layer там, где он ещё нужен. Новые production FBD execution paths на Python запрещены. Существующие Python модели и executors маркируются LEGACY / NON-EXECUTING после переноса соответствующего consumer; удаление допускается только после consumer audit и Windows/Linux acceptance.

## 3. Каноническая модель

Минимальные сущности FBD:
- `ProjectId`, `StationId`, `PageId`, `BlockId`, `PortId`, `ConnectionId`;
- `BlockTypeId` и immutable `BlockTypeVersion`;
- типизированные входные/выходные порты с направлением, cardinality и правилами соединения;
- параметры блока с типом, единицами измерения, диапазонами и defaults, заданными библиотекой;
- явные связи между выходом и входом; неявное преобразование типов запрещено;
- execution domain / task binding с явным периодом, фазой, deadline и приоритетом;
- schema version, compiler version, runtime ABI version, Artifact ID и Generation.

Каждый блок имеет стабильную семантику и версионируемую реализацию. Имя/иконка/описание блока не определяют его поведение. Единицы измерения являются частью type checking; несовместимые размерности не соединяются без явного проверенного conversion block.

## 4. Типы и семантика сигналов

Начальный набор scalar types: Boolean, signed/unsigned integer фиксированной ширины, Float32, Float64, String с ограничением длины, Enum с версионируемым набором значений. Дополнительные типы (структуры, массивы, временные ряды) добавляются отдельными версиями ABI.

Каждый runtime signal несёт как минимум:
- типизированное значение;
- quality (GOOD / UNCERTAIN / BAD / COMM_LOST и явно определённые дополнительные состояния);
- source / provenance identity;
- source timestamp при наличии и runtime receive/commit timestamps;
- sequence, Generation и Artifact ID;
- единицы измерения и schema/type version.

Неизвестное, устаревшее или невалидное значение не преобразуется молча в GOOD или в безопасное числовое значение. Политика распространения quality задаётся семантикой конкретного блока и проверяется тестами.

## 5. Исполнение и scheduler

- FBD Scheduler принадлежит Rust Station Runtime; один активный владелец execution state на Station/Generation.
- Граф компилируется в явный execution plan; топологический порядок и допустимые feedback loops определяются compiler rules, а не порядком отображения блоков на странице.
- Циклы допускаются только через явные stateful/delay primitives с заданной дискретизацией и reset semantics.
- Periodic tasks имеют bounded execution time, deadline, overrun policy и наблюдаемые счётчики.
- Детерминированность означает фиксированную семантику порядка, типов, округления и обработки ошибок; недетерминированные внешние операции выполняются через явные asynchronous input/output boundaries.
- Один зависший граф/task не должен блокировать ingestion остальных Worker lanes или независимые execution domains.
- Runtime не выполняет неограниченные allocations, recursion, queue growth или retry loops в цикле управления.

## 6. Точки, команды и протоколы

FBD output может быть внутренним signal, вычисленной точкой или запросом команды. Вычисленная точка публикуется через canonical Point/Signal Runtime с quality, timestamps, sequence, Artifact ID и Generation.

Физические команды не записываются напрямую в C Worker и не обходят Command Engine. Все команды проходят существующие LEASE → ARB → VALID проверки, RBAC/Access Lease, Priority Arbitration/Fencing, Generation, Quality и Interlock. ACK/NACK остаётся отдельным от физического readback. При отказе runtime, потере lease, несовпадении Generation или неопределённом качестве команда отклоняется fail-closed.

Protocol Workers остаются C-only и предоставляют I/O. Они не исполняют FBD и не владеют инженерной логикой.

## 7. Artifact activation и совместимость

FBD IR входит в подписанный/доверенный Station Artifact. Активация использует Artifact ID + Generation и stage/validate/activate transaction. Runtime проверяет:
- подпись и доверенный источник артефакта;
- совместимость compiler version, IR schema и runtime ABI;
- полный набор block type implementations;
- все task budgets, memory limits и connection invariants;
- отсутствие неподдерживаемых/legacy block implementations.

Новый Artifact не смешивается с состоянием старого поколения. При неуспешной подготовке активный Artifact остаётся неизменным; при неопределённом исходе activation runtime применяет fencing/quarantine и не выполняет смешанное поколение.

## 8. Диагностика и тестирование

Обязательны unit/property tests для типов, units, compile determinism, connection validation, cycle detection, quality propagation, numeric edge cases и block semantics. Интеграционные тесты должны покрывать artifact build → stage → activate → execute → publish point → command gateway, включая rollback, restart, stale generation, queue saturation, deadline overrun и fault injection.

Один и тот же golden FBD corpus и ожидаемые результаты используются на Windows и Linux. Для каждого standard block нужны versioned specification, reference vectors и acceptance tests. Неподдерживаемые блоки дают compile error, а не заглушку.

## 9. Поэтапная реализация

1. **Runtime contract:** зафиксировать typed Point/Signal envelope, quality semantics, sequence, Generation, Artifact identity и runtime ownership API.
2. **FBD type system:** типы портов, units, block registry/versioning, connection validator и deterministic diagnostics.
3. **Compiler / IR:** стабильный сериализуемый IR, deterministic build, compatibility checks и artifact integration.
4. **Scheduler core:** execution plan, periodic tasks, bounded budgets, stateful primitives, quality propagation и observability.
5. **Standard library:** базовые logic, compare, math, selector, timer, latch, edge, conversion и HVAC-oriented blocks; каждый блок с golden tests.
6. **Workbench integration:** HTML5 editor через Rust APIs, compile diagnostics, online monitoring и safe deployment.
7. **Migration:** перенос проектов, consumer audit, запрет Python execution, затем удаление legacy runtime.

Этапы 1–4 выполняются как Rust-first engineering workstream параллельно с закрытием production Supervisor provisioning. Реальная production активация FBD включается только после готовности соответствующих Station Runtime и Artifact gates.

## 10. Текущая граница готовности

Первый Rust implementation foundation теперь существует: type system / Graph Validator / deterministic IR в Engineering Core; bounded Boolean execution, DELAY state boundary, fixed-period scan scheduler и привязка FBD outputs к canonical Station Points — в Rust Station Runtime.

Эта реализация **не является production accepted**. Ограничения, написанные тесты и оставшиеся gates перечислены в [FBD Runtime implementation status](FBD_RUNTIME_IMPLEMENTATION_STATUS_DEV610_RU.md). В частности, ещё отсутствуют полная numeric/block library, signed Artifact activation integration, authenticated Worker input adapter, полная provenance chain, command integration и Windows/Linux E2E acceptance.

Статусы SPECIFIED, IMPLEMENTED, TESTED и ACCEPTED указываются отдельно. Наличие теста не означает, что он прошёл; наличие библиотеки не означает, что она подключена к production composition root.

Любая реализация должна соответствовать этому ADR и нормативному ADR критического Runtime/Data Plane. При конфликте действует более строгая fail-closed граница.
