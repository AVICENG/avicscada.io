# DEV420 — normative timing correction and broadcast DER handling

Дата: 2026-12-02  
PR #124: Draft  
Статус: SOURCE IMPLEMENTED / REGRESSION SOURCE ADDED / EXACT-HEAD CI PENDING

## Корректировки после сверки с Addendum ce к ANSI/ASHRAE 135-2020

- Исправлен верхний предел Tusage_timeout: 35 ms, а не 100 ms. Нижний предел 20 ms сохранён.
- Значения 36..100 ms теперь отклоняются validator-ом.
- В IDLE добавлена отдельная обработка broadcast BACnet Data Expecting Reply: кадр передаётся верхнему уровню, но не переводит станцию в ANSWER_DATA_REQUEST и не вызывает ответ на broadcast.
- Добавлен regression case на broadcast DER.

## Нормативная основа

ANSI/ASHRAE Addendum ce к Standard 135-2020, изменения Clause 9.5.3 и Clause 9.5.6; утверждён 21.01.2022. В Addendum явно ограничен Tusage_timeout: 20 ms по умолчанию/минимум, отправитель может увеличить, но не более 35 ms.

## Статус

Это исправление нормативной совместимости, не добавление серийного I/O. FSM и worker остаются не принятыми до exact-head Windows/Linux CTest, полного transition matrix, RS-485 HAL, Rust SerialLease, Supervisor lifecycle и Station Runtime Data Plane.
