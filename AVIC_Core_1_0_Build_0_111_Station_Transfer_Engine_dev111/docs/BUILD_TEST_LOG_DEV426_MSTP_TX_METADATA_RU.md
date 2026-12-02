# DEV426 — BACnet MS/TP explicit transmit metadata

Дата: 2026-12-02
PR #124 — Draft

## Реализация

- FSM output теперь содержит локальный source MAC, destination MAC и outbound frame type.
- TOKEN адресуется к подтверждённому next_station; POLL_FOR_MASTER — к poll_station.
- REPLY_TO_POLL адресуется источнику принятого Poll For Master.
- Для отложенного ответа FSM сохраняет MAC исходного requester в pending_reply_address; SEND_REPLY и REPLY_POSTPONED используют сохранённый адрес, а не адрес следующего произвольного input.
- Для SEND_QUEUED_FRAME выход содержит destination из queued frame metadata; тип кадра остаётся UNKNOWN, потому что байты и тип готового кадра принадлежат bounded TX queue/codec, а FSM не должен подменять их.
- Зарезервированный queued destination 128..254 отклоняется до изменения FSM и output.

## Регрессии

Добавлены проверки:
- передача queued destination в output;
- TOKEN destination и frame type;
- адрес назначения reply и postponed reply после отдельного шага FSM;
- повторный requester не переиспользует предыдущий адрес;
- invalid queued destination отклоняется атомарно (FSM и output byte-for-byte неизменны).

## Границы и статус

- FSM остаётся детерминированным pure-C ядром: UART, monotonic clock и SendFrame принадлежат будущему HAL/worker integration.
- Не заявляется наличие RS-485 HAL, Supervisor Serial Lease, IPC v1 или Station Runtime Data Plane.
- Worker по-прежнему fail-closed, exit 78; NOT OPERATIONAL.
- CTest Linux/Windows и ASan/UBSan должны завершиться на exact HEAD прежде чем регрессии будут считаться пройденными.
