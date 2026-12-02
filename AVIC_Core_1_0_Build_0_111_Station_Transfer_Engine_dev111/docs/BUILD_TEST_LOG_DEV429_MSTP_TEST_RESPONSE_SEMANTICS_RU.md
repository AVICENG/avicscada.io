# DEV429 — корректный ответ BACnet MS/TP на Test-Request

Дата: 2026-12-02
PR #124 — Draft

## Изменение

- FSM сохраняет адрес исходного requester и ожидаемый тип ответа для принятого адресованного запроса.
- На DATA_EXPECTING_REPLY ожидаемый ответ остаётся DATA_NOT_EXPECTING_REPLY.
- На TEST_REQUEST FSM теперь формирует TEST_RESPONSE, а не ошибочно подменяет его DATA_NOT_EXPECTING_REPLY.
- Тип ответа хранится в состоянии FSM между приёмом запроса и последующим шагом формирования TX metadata.
- Отложенный сценарий REPLY_POSTPONED остаётся отдельным действием и не подменяет тип обычного своевременного ответа.

## Регрессия

- Добавлен тест test_request_uses_test_response: проверяются действие SEND_REPLY, исходный MAC назначения, TEST_RESPONSE и переход в IDLE.
- Сохранены тесты DATA_EXPECTING_REPLY и REPLY_POSTPONED.
- Architecture Gate дополнен проверками pending_reply_type и тестового маркера.

## Архитектурные границы

Это изменение относится только к pure-C FSM. Оно не добавляет UART/RS-485 HAL, не открывает serial device и не обходит Rust Supervisor Serial Lease. Worker остаётся fail-closed (exit 78), без operational claim. Python discovery/protocol fallback не добавляется.

## Проверки

Изменения записаны в GitHub PR #124. Локальный CTest в этой среде не запускался. Exact-HEAD Linux/Windows и ASan/UBSan CI должны завершиться успешно; до этого тесты не считаются пройденными. Физический RS-485 acceptance отсутствует.
