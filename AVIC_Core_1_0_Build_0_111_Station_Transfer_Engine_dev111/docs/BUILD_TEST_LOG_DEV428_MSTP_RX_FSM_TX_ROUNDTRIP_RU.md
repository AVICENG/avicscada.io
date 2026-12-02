# DEV428 — MS/TP receive-to-response transmit roundtrip

Интеграционный тест расширен до контрольного цикла:

1. RX Parser декодирует корректный POLL_FOR_MASTER.
2. MAC FSM получает только декодированные адреса/тип и формирует SEND_REPLY_TO_POLL.
3. Тест сохраняет фактические TX metadata из callback FSM output.
4. TX action encoder кодирует именно эти metadata в wire frame.
5. Frame decoder подтверждает REPLY_TO_POLL_FOR_MASTER от station 5 к station 9.

RX/FSM test target теперь линкуется с TX action encoder. Проверяется реальная связка RX → FSM → TX encoder, а не вручную сконструированный TX кадр.

Границы остаются прежними: UART/RS-485 физический TX, turnaround timing, collision detection, retry scheduling, worker event loop, Rust Serial Lease и Supervisor lifecycle ещё не реализованы. CI на exact HEAD должен подтвердить сборку и тест.
