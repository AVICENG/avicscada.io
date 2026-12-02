# AVIC Core — DEV389: Modbus C Worker STOP v1

Дата: 2026-12-02
PR: #124 (Draft)

## Изменение

Modbus TCP и Modbus RTU executable используют общий C entrypoint, поэтому общий STOP v1 обработчик присутствует в обоих отдельных бинарниках. Он принимает только STOP payload с ровно двумя полями:
- `stop_version = 1`;
- `lifecycle_attempt_id` — UUID.

При валидном запросе Worker закрывает Modbus transport, сбрасывает started state, отправляет `stop_ack` с тем же lifecycle_attempt_id. Ответный envelope коррелирует к исходному request `message_id`. После записи ACK процесс завершает работу.

Невалидный payload, неподдерживаемая версия, отсутствующий или некорректный attempt ID получают `INVALID_STOP`; процесс не подтверждает остановку и не завершает работу.

Старый `shutdown` command пока сохранён для transitional compatibility. Production Supervisor должен перейти на STOP v1 и не использовать этот legacy путь.

## Тесты

В compiled-worker IPC acceptance добавлены:
- malformed STOP v1 отвергается как `INVALID_STOP`;
- валидный STOP v1 возвращает `stop_ack`;
- response correlation_id равен исходному STOP request message_id;
- ACK содержит ровно ожидаемые stop_version и lifecycle_attempt_id;
- процесс завершается после записи ACK.

Тест исполняется на TCP Worker binary; оба TCP/RTU executable используют один и тот же compile-time-bound handler. Отдельная RTU manager regression также запускается в Linux, ASan/UBSan и Windows UCRT64 jobs (DEV387).

Architecture Gate проверяет STOP v1 handler и compiled-worker regression markers.

## Что НЕ закрыто

- Rust `ManagedWorker::stop()` пока не отправляет этот STOP request и не ждёт ACK.
- Rust STOP v1 ACK validator DEV388 пока не подключён к реальному Supervisor receive path.
- Нет проверки OS process identity до/после ACK в stop flow.
- Нет bounded wait/reap после ACK; нет end-to-end quarantine на потерянный/повторный/чужой ACK и timeout reap.
- BACnet/IP, BACnet MS/TP, KNX, MQTT, SNMP и остальные C Workers ещё не доказали единый STOP v1 parity.
- Supervisor lifecycle ownership и Rust serial lease остаются обязательными.
- Локальные CMake/pytest и физические COM/RS-485 проверки в этой сессии не выполнялись.

## Статус

| Участок | Статус |
|---|---|
| STOP v1 ACK schema validator (Rust) | IMPLEMENTED contract |
| Modbus TCP/RTU C STOP v1 responder | IMPLEMENTED |
| Modbus malformed/valid ACK tests | IMPLEMENTED, exact-head CI pending |
| Supervisor request/ACK/reap integration | NOT IMPLEMENTED |
| STOP v1 parity for all C Workers | NOT IMPLEMENTED |
| Windows/Linux fault-injection acceptance | NOT TESTED |

PR #124 остаётся Draft. Никакой общей lifecycle готовности не заявляется.
