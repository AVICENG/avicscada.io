# AVIC Core — DEV399: drain pre-STOP in-flight IPC responses

Дата: 2026-12-02
PR: #124 (Draft)

## Найденный дефект

При остановке у Worker могут оставаться ранее отправленные запросы в `outstanding_requests` или уже принятые ответы в inbound mailbox. Если безусловно очистить mailbox, теряется валидный response; если считать любой первый входящий frame STOP ACK, корректный ответ на предыдущую операцию будет ошибочно отклонён.

## Исправление

- До отправки STOP Supervisor собирает correlation IDs всех outstanding requests и уже принятых mailbox frames.
- Inbound mailbox больше не очищается при входе в STOP v1.
- Во время ожидания STOP ACK ответы, которые относятся к зафиксированному pre-STOP correlation set, принимаются только после стандартной проверки scope/Generation/correlation и удаляются из mailbox как завершение ранее начатых операций.
- Первый STOP ACK по-прежнему должен пройти строгую проверку STOP v1 и process identity.
- После STOP ACK Supervisor закрывает stdin и drain-ит stdout до EOF; любые новые/повторные кадры после ACK отвергаются.

## Регрессия

В интеграционном тесте перед STOP ставится в очередь обычный `read` request. Test Worker возвращает correlated `error/unsupported_operation` для этого запроса, затем отвечает на STOP v1. Supervisor обязан обработать pre-STOP response и успешно завершить STOP, не смешивая две корреляции.

## Ограничения

- Это проверка control-plane IPC и lifecycle. Она не доказывает протокольную отмену активного BACnet/Modbus transaction на стороне устройства.
- Worker обязуется прекратить admission новых операций при STOP; конкретная protocol cancellation policy и физическое завершение незавершённых запросов остаются частью acceptance каждого драйвера.
- Exact-head Rust Windows/Linux CI ещё не завершён; локальный cargo test не запускался.
- PR #124 остаётся Draft.
