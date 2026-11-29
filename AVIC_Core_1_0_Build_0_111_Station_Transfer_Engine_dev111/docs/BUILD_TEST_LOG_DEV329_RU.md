# DEV329 — correlation registry и защита ответов IPC

Дата: 29.11.2026  
Ветка: `runtime/supervisor-correlation-fence-dev329`  
Статус: implementation; CI ожидается.

## Цель

Исключить принятие ответа Worker, который не относится к реально отправленной команде, уже завершённому запросу или истёкшему запросу. Ограничить число одновременных незавершённых операций.

## Изменения

- Добавлен bounded registry исходящих запросов: максимум 128 незавершённых message_id на Worker.
- При успешной постановке outbound envelope в очередь его message_id регистрируется с response deadline 30 секунд.
- Дубликат message_id, повторно отправленный пока запрос активен, отклоняется.
- Ответ с correlation_id принимается только если он совпадает с зарегистрированным message_id; после принятия запись удаляется.
- Повторный ответ, неизвестный correlation_id и опоздавший ответ отклоняются fail-closed.
- Для асинхронных событий без correlation_id разрешён ограниченный набор типов: event, sample, device_discovered, point_discovered, fault, diagnostics, status.
- Асинхронное событие не может нести correlation_id, кроме status, который может быть как событием, так и ответом на запрос.
- Ответ без correlation_id запрещён.
- Истечение response deadline приводит к ошибке и изоляции Worker при следующем обмене; при следующей попытке отправки просроченные запросы также приводят к остановке Worker.
- Добавлены тесты корреляции, отклонения неизвестных/повторных ответов и лимита 128 запросов.

## Проверки

- Rust Supervisor CI Linux + Windows (fmt, cargo test, Clippy) ожидается.
- Полная AVIC Core CI ожидается отдельно.
- Локальный cargo запуск в этой сессии не выполнялся.

## Границы текущей реализации

- Таймаут response проверяется при следующем приёме/отправке IPC; автономный фоновый watchdog ещё не реализован.
- Registry находится в памяти процесса Supervisor и не переживает его перезапуск; durable epoch и fencing на уровне daemon — отдельный обязательный этап.
- Authenticated READY, защищённый Control API, Windows Service/systemd daemon и Python DriverManager migration остаются открытыми.
- Нельзя объявлять Supervisor production-ready и удалять Python NativeDriverWorker до сквозной acceptance.

## Решение

DEV329 связывает ответы с реально отправленными командами и ограничивает незавершённые запросы. Это закрывает важный участок IPC correlation, но не заменяет authenticated READY и durable process epoch.
