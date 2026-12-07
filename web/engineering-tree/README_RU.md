# HTML5 Engineering Tree — первый потребитель Rust API

Статус: **SOURCE IMPLEMENTED / BROWSER E2E PENDING / HOST INTEGRATION PENDING**.

## Назначение

Это отдельный HTML/CSS/JavaScript consumer для Rust Engineering API. Он не импортирует Python, не вызывает Python endpoints и не содержит runtime execution logic.

- Конфигурационное дерево читает через `GET /api/v1/projects/{project_id}/tree/children`.
- Live Runtime Overlay читает через `GET /api/v1/projects/{project_id}/applications/{application_id}/stations/{station_id}/runtime/points`.
- Runtime snapshot хранится только в памяти вкладки и никогда не записывается в Project Store.
- UI показывает Quality, Generation и Sequence без подмены отсутствующих значений.
- Дерево использует offset pagination; страницы дочерних узлов загружаются по требованию.
- Запросы same-origin используют текущую пользовательскую сессию (`credentials: same-origin`). Секреты, токены и пароли в HTML/JS не хранятся.

## Запуск / интеграция

Файлы пока являются отдельным статическим frontend-пакетом:
- `index.html`
- `tree.css`
- `tree.js`

Их должен раздавать доверенный HTTP host с того же origin, что и Rust Engineering API, после пользовательской аутентификации. Сам Rust Engineering API router пока не включает static-file serving и не является самостоятельным сетевым listener. Не подключать старый Python Workbench как скрытый backend для этого UI.

Открытие: `/engineering-tree/?project=<project-id>`, либо ввести Project ID в форме.

## Ограничения

- Это read-only Engineering Tree + live snapshot consumer, не полноценная Niagara-подобная инженерная станция.
- Нет browser E2E и подтверждения совместимости с реальным auth middleware.
- Нет WebSocket/SSE подписки; обновление Runtime выполняется вручную.
- API v1 ограничивает один Runtime snapshot размером до 4096 точек; paging Runtime snapshot ещё не реализован.
- Нет команд записи, discovery, настройки драйверов, редактирования Station/FBD, alarms/history.
- Не подтверждено, что static assets смонтированы в продуктовый Rust host.
- Не считать PR принятым или готовым к эксплуатации до Linux/Windows Rust CI, browser tests и host integration.

## Приёмка следующего этапа

1. Host монтирует static assets same-origin без Python.
2. Реальная сессия проходит auth middleware; отсутствие `engineering.tree.read`, `engineering.runtime.read` и Project grant корректно блокируется.
3. Browser E2E: загрузка Project → раскрытие Application/Station/Network/Driver/Device/Points → Runtime snapshot.
4. Проверить пустое значение, Good/Uncertain/Bad/CommLost, недоступный Runtime, Generation replacement и config revision conflict.
5. Проверить >100 дочерних узлов и все страницы; >4096 точек должно давать явную ошибку API, а не частичный «успешный» snapshot.
6. Только после этого подключать непрерывные обновления и дальнейшие инженерные функции.
