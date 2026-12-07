# Каноническая точка: FBD ↔ Graphics

Статус: **CONTRACT IMPLEMENTED / PERSISTENCE AND HTTP API NOT IMPLEMENTED / ACCEPTANCE PENDING**.

## Цель

Свести дерево, FBD/Wiresheet и Graphics/PX к одной модели Point. Это соответствует инженерному рабочему процессу Niagara Workbench: инженер выбирает оборудование/точку в дереве, использует точку в логике и повторно использует её в графической странице. В AVIC сохраняется собственная Rust-модель и API; это не заявление о совпадении внутренних реализаций Tridium.

## Каноническая идентичность

Физическая или виртуальная точка существует ровно один раз в StationDomainDocument.stations[].points[].

Идентичность в API и binding request:
- Project ID + Project revision;
- Application ID + Application revision;
- Station ID + Station revision;
- Station document revision;
- Point ID + Point revision.

PointOwner остаётся владельцем/происхождением точки:
- Physical — точка принадлежит подтверждённому Device/Driver/Network;
- Virtual — виртуальная точка;
- FbdDerived — точка является выходом конкретного FBD block/port в конкретном Application.

FBD и Graphics не создают копии Point, не присваивают новые Point ID и не переносят в себя физический адрес или live value.

## Два типа потребителей

### FBD/Wiresheet

FbdInput ссылается на Application ID + Block ID + Port ID. Контракт проверяет:
- блок существует в каноническом Application graph;
- порт существует в точной версии Block Type Registry;
- порт имеет направление Input;
- scalar и unit совпадают строго, включая единицы измерения;
- source Point не является write-only;
- FBD-derived output не может повторно входить в тот же Application через Point binding: внутриграфовые связи обязаны оставаться явными GraphConnection, чтобы не обходить анализ циклов;
- все ожидаемые Project/Application/Station document/Station/Point revisions совпадают.

Выход FBD публикуется как канонический Station Point с PointOwner::FbdDerived { application_id, block_id, port_id }. Для него проверяется, что ссылка ведёт на существующий Output port, а тип совпадает. Это не отдельная копия выхода в графике.

### Graphics / PX

GraphicElement ссылается на Application ID + Page ID + Element ID и указывает роль:
- Display — отображение значения;
- Animation — анимация/состояние символа от значения;
- CommandTarget — поверхность запроса команды.

Тип элемента берётся из проверенного widget/port descriptor. Он не выводится из подписи или значения в браузере. Для Display/Animation запрещена write-only точка. Для CommandTarget требуется writable Point с направлением Output/Bidirectional. Сам Graphics widget не пишет напрямую: запрос команды должен идти только через Rust Command Engine, с RBAC, lease/authority, arbitration/fencing, generation, quality и interlock.

## Реализация текущего среза

rust/avic-engineering-core/src/point_binding_contract.rs:
- типизированный PointBindingRequest;
- раздельные preconditions Project, Application, Station document, Station и Point;
- строгая проверка source Point;
- проверка FBD input ports по Block Type Registry;
- проверка FBD-derived Point против output port;
- единый type checker для Graphics display/animation/command targets;
- строгая конвертация стабильных Station unit codes в FBD Unit; неизвестная единица отклоняется;
- запрет прямого command/write пути из Graphics;
- запрет скрытого feedback ребра FBD output → Point binding → FBD input в том же Application.

Модуль является чистым контрактом/валидатором. Он не хранит bindings и не исполняет операции.

## Что ещё обязательно до функционального редактора

1. Rust canonical persistence для FBD input bindings и Graphics documents/elements; никаких параллельных Python stores в новой линии.
2. Atomic CAS write API с проверкой всех revisions и аудитом; stale revision возвращает Conflict.
3. Сервис зависимостей Point: список ссылок из FBD, Graphics/PX, alarms, history, schedules и других consumers. Удаление Point запрещено при наличии ссылок; сначала preview всех зависимостей.
4. Read API: Point detail + binding references + typed consumer descriptors.
5. HTML Workbench: открыть Point из дерева → FBD page/port; из FBD port → canonical Point; из Graphics element → тот же Point; backlinks и breadcrumbs.
6. Один общий Point Property Sheet; live value/quality показываются отдельным Runtime overlay и не записываются в конфигурацию.
7. Runtime rendering Graphics читает Point Runtime snapshot/subscription. Command widgets обращаются к Command API, никогда к Worker.
8. Тесты persistence/restart, concurrent edit, stale revisions, broken references, type/unit mismatch, unauthorized user, deleted Point in use, generation replacement, FBD/Graphics round-trip.

## Niagara 5 ориентир и границы сравнения

Сверяем пользовательский инженерный цикл и функциональные категории Workbench: Nav tree, Property Sheet, Wiresheet, PX/Graphics, palette, point references, cross-navigation, validation, dependency awareness и runtime value presentation. Не копируем закрытую реализацию Tridium и не утверждаем, что знаем внутренние механизмы Niagara 5, которые не опубликованы.

## Статус

| Уровень | Статус |
|---|---|
| Canonical Point source model | Есть в Rust Station Model |
| FBD graph + versioned port registry | Есть в Rust Engineering Core |
| FBD-derived Point identity | Есть в Rust Station Model |
| Shared typed binding validator | Реализован в этом срезе |
| Persistent FBD external bindings | Не реализовано |
| Rust Graphics document/element model | Не реализовано |
| Atomic binding write API / audit | Не реализовано |
| HTML cross-navigation and editors | Не реализовано |
| Runtime Graphics renderer / command widget | Не реализовано |

Не считать этот контракт завершённым сквозным Point ↔ FBD ↔ Graphics workflow до реализации и приёмки всех незакрытых пунктов.
