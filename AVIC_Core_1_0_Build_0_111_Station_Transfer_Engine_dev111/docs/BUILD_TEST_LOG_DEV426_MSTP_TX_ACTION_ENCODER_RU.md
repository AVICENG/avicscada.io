# DEV426 — MS/TP FSM TX action encoder

## Реализовано

- Добавлен отдельный модуль `mstp_tx_action`: переводит разрешённые FSM TX actions в wire-format BACnet MS/TP через общий frame codec.
- Реализованы контрольные кадры TOKEN, POLL_FOR_MASTER, REPLY_TO_POLL и REPLY_POSTPONED.
- Для SEND_QUEUED_FRAME и SEND_REPLY требуется явный application payload; payload не синтезируется и не теряется молча.
- Проверяются согласованность action/frame type, MAC адреса, broadcast ограничения, длина и наличие payload.
- Для действий без передачи возвращается NO_FRAME, не создавая ложный wire output.
- Модуль не выполняет UART write, не управляет таймерами, не меняет FSM и не получает владение serial device.
- Добавлен CTest с encode→decode roundtrip для TOKEN и queued application frame, проверкой payload, REPLY_POSTPONED, invalid destination и non-TX action.
- CMake подключает модуль к frame codec/FSM, включает строгие warning flags и ASan/UBSan target.

## Архитектурные границы

Это encoder отдельного TX action, не serial scheduler и не полноценный MS/TP Worker. Пока отсутствуют UART/RS-485 HAL, физический SendFrame, baud/turnaround/silence timing, bounded TX queue, интеграция с worker event loop, Rust Serial Lease и Supervisor lifecycle, а также Station Runtime Data Plane и BACnet NPDU/APDU services. Worker остаётся fail-closed.

## Проверка

Изменения закоммичены в PR #124. Exact-HEAD Linux/Windows CI и локальный CMake/CTest ещё должны подтвердить компиляцию и тесты; никаких passed результатов заранее не заявляется.
