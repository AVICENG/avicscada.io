# DEV418 — MS/TP MAC timing profile foundation

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: SOURCE IMPLEMENTED / REGRESSION SOURCE ADDED / EXECUTION AND EXACT-HEAD CI NOT VERIFIED / WORKER NOT OPERATIONAL

## Что добавлено

- Введён отдельный pure-C модуль `mstp_mac.h/.c`: девять нормативных master MAC states, включая обязательное `ANSWER_DATA_REQUEST`; enum пока является словарём состояний, а не исполняемой FSM.
- Добавлена строгая валидация station address (0..127), Max_Master (station..127), Max_Info_Frames (1..255), Tusage_timeout (20..100 ms).
- Зафиксирован timing profile: Tno_token=500 ms, Treply_timeout=255 ms, Tslot=10 ms, Treply_delay=250 ms, Npoll=50, Nretry_token=1, Nmin_octets=4.
- Добавлен расчёт индивидуального token-generation slot: [500 + 10*TS, 500 + 10*(TS+1)) ms с 32-bit промежуточной арифметикой.
- Добавлены positive/negative C regression cases для границ профиля и slot calculations.

## Нормативная сверка

Реализация timing profile сверена с Clause 9.5.2 и 9.5.6 ISO 16484-5:2017: Tno_token, Treply_timeout, Tslot, Tusage_timeout range, Treply_delay, Npoll, Nretry_token и Nmin_octets. Master state inventory включает все девять состояний Figure 9-4, включая ANSWER_DATA_REQUEST.

## Границы этого изменения

- Это не MAC transition engine: условия/переходы девяти состояний ещё не реализованы.
- Не реализованы monotonic clock integration, timer scheduler, Poll For Master, Reply-To-Poll, Token transmission/retry, RS-485 HAL, SerialLease и Supervisor lifecycle.
- Worker entrypoint остаётся fail-closed (exit 78); никакого operational readiness не заявляется.
- Upstream stack license inventory/release compliance остаётся отдельным gate.

## Проверки

- Добавлен CTest target `avic_bacnet_mstp_mac_tests`.
- Локальный CMake/CTest не запускался в этой среде.
- Exact-HEAD Linux/Windows CTest и sanitizer CI ожидаются; pass не засчитывается до получения результатов.
- Физический RS-485 и multi-master acceptance отсутствуют.

## Следующий шаг

DEV419: реализовать pure-C transition engine с явными inputs/events, actions и guards по Clause 9.5.6. Сначала покрыть таблицу переходов и граничные timer conditions тестами; затем связать actions с отдельным serial HAL, не открывающим порт в обход Rust-owned SerialLease.
