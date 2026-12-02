# DEV415 — BACnet/IP monotonic deadlines for Discovery and ReadProperty

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: SOURCE IMPLEMENTED / SIMULATOR ASSERTION ADDED / EXACT-HEAD CI PENDING / NOT ACCEPTED

## Причина изменения

DEV413 использовал фиксированное увеличение elapsed time на 100 ms за каждую итерацию receive loop. Если datalink_receive возвращался раньше из-за входящего трафика, Worker засчитывал полные 100 ms, хотя они фактически не прошли. При высокой частоте I-Am/ответов окно Discovery могло преждевременно завершаться; тот же механизм искажал TSM timer в ReadProperty.

## Реализовано

- Добавлен единый helper monotonic_milliseconds(): Windows использует GetTickCount64(), Linux — clock_gettime(CLOCK_MONOTONIC).
- Discovery deadline теперь вычисляется из реального монотонного elapsed time, а не количества циклов.
- receive timeout ограничен оставшимся временем до deadline и slice 100 ms.
- TSM timer получает фактически прошедшие миллисекунды между receive iterations.
- datalink maintenance вызывается по накоплению фактической секунды, включая более одного интервала при задержке процесса.
- ReadProperty использует тот же monotonic deadline и фактические delta для TSM timer.
- Ошибка чтения/регрессия монотонных часов возвращает явный MONOTONIC_CLOCK_FAILED; Worker не маскирует её под protocol timeout.
- Windows API GetTickCount64 подключён явно через windows.h.
- Simulator acceptance измеряет wall duration через time.monotonic_ns() и сверяет его с elapsed_ms, возвращённым C Worker: ожидаемое окно 1300..2200 ms при запросе 1500 ms, расхождение не более 250 ms.

## Архитектурные границы

- Протокольный стек и таймеры остаются внутри BACnet/IP C Worker.
- Python harness только измеряет время и проверяет ответ; не выполняет BACnet транспорт или APDU parsing.
- Не меняется Host Control, Rust Supervisor, Worker Data Plane или Command Gateway.
- Синхронная команда Discovery всё ещё не может быть прервана отдельной IPC-командой STOP во время исполнения; это отдельная задача event-loop refactor.
- BACnet MS/TP остаётся отдельным C Worker и NOT OPERATIONAL.

## Проверки

- Source diff внесён в PR #124.
- Добавлена проверка фактического elapsed time в pinned bacserv simulator harness.
- Компиляция Linux/Windows, sanitizer runs и simulator acceptance на exact HEAD ожидают GitHub Actions; до завершения CI результат не объявляется пройденным.
- Hardware acceptance и Station Runtime Data Plane ingress не выполнялись.

## Статус

BACnet/IP monotonic deadline fix: IMPLEMENTED IN SOURCE.  
Simulator timing regression: ADDED, EXECUTION PENDING.  
BACnet/IP Worker: NOT ACCEPTED.  
BACnet MS/TP Worker: NOT OPERATIONAL.  
PR #124 remains Draft.
