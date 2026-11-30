# Журнал сборки DEV341-B

## Этап
Общий framing Host Control v1.

## Изменения
- Добавлен rust/avic-system-runtime/src/host_control_transport.rs.
- Экспортирован модуль из lib.rs.
- Добавлена русская архитектурная заметка DEV341-B.

## Проверки
- Добавлены unit tests для корректного round-trip и негативных случаев.
- GitHub Actions CI запускается после публикации PR; до завершения CI результат не заявляется.
- Локальное выполнение тестов не заявляется.

## Известные ограничения
Нет реального transport listener, аутентификации peer, platform ACL, deadlines и Python client.
