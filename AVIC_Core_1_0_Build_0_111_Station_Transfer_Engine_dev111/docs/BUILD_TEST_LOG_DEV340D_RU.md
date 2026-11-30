# DEV340-D — журнал разработки единой очереди Runtime Host

## Изменения
- Добавлен `host_control_runtime` и экспортирован из crate.
- Supervisor создаётся непосредственно в выделенном owner thread через startup factory; его Windows HANDLE не переносится между потоками.
- Startup handshake возвращает ошибку создания Supervisor вызывающему коду до публикации client handle.
- Введена bounded очередь ёмкостью 128 команд.
- Client handles клонируются, но не получают доступа к Supervisor.
- Добавлены лимит 64 KiB на запрос, неблокирующий enqueue, one-shot response и graceful shutdown/join.
- Parsing/dispatch выполняются только внутри owner thread.

## Тесты
- Добавлены тесты нескольких client handles, ping/inventory, oversized/empty frame, invalid JSON и последующего успешного запроса.
- Добавлен тест ошибки инициализации Supervisor в owner thread.
- GitHub Actions DEV340-D: ожидают фактического запуска и завершения.
- Локальное выполнение не выполнялось.

## Ограничения
- UDS/Named Pipe transport не реализован.
- Нет peer authentication/ACL и OS service.
- Нет Python client или ownership migration.
- Не заявляется production readiness.

## Статус
DEV340-D — внутрипроцессная single-owner очередь для будущего транспорта. Приёмка зависит от Linux/Windows CI и дальнейших transport security tests.
