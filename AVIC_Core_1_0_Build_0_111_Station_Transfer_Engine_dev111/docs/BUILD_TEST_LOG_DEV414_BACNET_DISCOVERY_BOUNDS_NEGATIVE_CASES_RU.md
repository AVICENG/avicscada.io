# DEV414 — Negative acceptance для границ BACnet/IP Discovery

Дата: 2026-12-02

## Реализовано

В `tools/bacnet_c_worker_simulator_integration.py` добавлены пять отрицательных IPC-сценариев против реального BACnet/IP C Worker:

- отрицательная нижняя граница Device Instance;
- high < low;
- timeout_ms ниже допустимого минимума;
- max_devices выше фиксированного лимита 128;
- верхняя граница выше BACnet_MAX_INSTANCE (4194303).

Каждый сценарий требует `discover_error` с кодом `INVALID_DISCOVERY`. После отрицательных запросов интеграционный сценарий выполняет штатный Who-Is/I-Am Discovery, ReadProperty ACK, BACnet Error и STOP v1 с монотонными sequence.

## Архитектурные границы

- Протокольная логика остаётся в BACnet/IP C Worker.
- Python-файл — только тестовый harness, запускающий C Worker и pinned bacserv; он не выполняет BACnet transport/APDU parsing.
- Лимит результатов и таймаут остаются bounded.
- STOP v1 не меняется. Текущий Discovery выполняет синхронный receive loop и пока не может быть прерван отдельной IPC-командой STOP, пока команда обрабатывается. Это известное ограничение, не объявляется решённым.
- BACnet MS/TP остаётся отдельным worker target и NOT OPERATIONAL.

## Проверки и статус

- Изменён только simulator integration test harness.
- Сценарии добавлены, но локально и в CI ещё не исполнены на exact HEAD.
- Exact-HEAD CI: ожидает отдельной проверки после фиксации HEAD; отсутствие результата не трактуется как успех.
- BACnet/IP: IMPLEMENTED partial Discovery + новые negative test cases; NOT ACCEPTED.
- BACnet MS/TP: NOT OPERATIONAL.
- Не заявляются Windows/Linux pass, аппаратная приёмка, STOP/Discovery cancellation или Station Runtime ingress.
