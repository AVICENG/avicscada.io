# DEV319.11 — BACnet Reliability quality correction

Дата: 29.11.2026

## Причина

Полная AVIC Core CI для PR #33 на HEAD `38d920c2a5823f8147ab75c1d2b45282f35e5ad7` выявила одну регрессию в двух Linux jobs:
- Python 3.11: 31,595 passed, 1 failed, 19 skipped.
- Python 3.13: 31,595 passed, 1 failed, 19 skipped.
- Падающий тест: `test_inspection_snapshot_does_not_mark_faulted_reliability_good`.
- При BACnet Reliability enum 7 snapshot возвращал `uncertain`, тогда как утверждённый контракт теста требует `unreliable`.

## Исправление

- Добавлен строгий распознаватель стандартных BACnet Reliability fault enum 1..23.
- В inspection snapshot такие значения дают `unreliable`.
- Enum 0 остаётся единственным числовым no-fault.
- Missing, malformed, boolean и неизвестные/out-of-range значения остаются `uncertain`.
- Приоритеты Status_Flags не изменены.
- Обновлён `docs/BACNET_C_WORKER_RU.md`.

## Приёмка

Новый Linux/Windows полный AVIC Core CI обязателен. До его завершения PR #33 остаётся Draft; hardware acceptance на Trend BACnet controller остаётся отдельным обязательным этапом.
