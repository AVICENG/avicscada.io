# Рабочее направление: история, аварии и расписания

## Цель
Реализовать независимые, согласованные с Station Runtime сервисы history/trends, alarms/events и schedules с едиными точками/временем/качеством, устойчивым хранением и опубликованными UI/API контрактами.

## Область работ
- History: typed samples, timestamps, quality, collection policies, retention, recovery, queries, rollups.
- Trends: time-series queries, ranges, aggregation, gaps, stale/bad quality visualization contract.
- Alarms/events: lifecycle, active/normal, ack отдельно от устранения причины, priorities, routing/recipients, audit trail.
- Schedules: typed weekly/calendar schedules, exceptions, timezone/DST semantics, validation, effective-value calculation.
- Runtime services, persistence/WAL boundaries, retention and export.
- APIs/contracts для Workbench и published pages.

## Не входит
- Нельзя смешивать alarm acknowledgement с физическим устранением аварии.
- Нельзя позволять UI или C workers напрямую изменять хранилища.
- Графический chart editor и dashboard layout относятся к UI/graphics направлениям.
- Python отсутствует.

## Архитектурные владельцы
Rust Station Runtime владеет сбором runtime data и сервисами исполнения. Rust storage/service layer владеет устойчивостью, запросами и восстановлением. HTML/JS отображает данные через API.

## Последовательность
1. Проверить текущие history/alarm/schedule модели и WAL ownership.
2. Зафиксировать timestamp, quality, ordering, retention и recovery contracts.
3. Реализовать history ingestion/query и тесты восстановления.
4. Реализовать alarm state machine, ack, routing и audit.
5. Реализовать schedule evaluator с timezone/DST и исключениями.
6. Подключить trends/alarms/schedules UI через стабильные API.

## Критерии готовности
- Данные сохраняют timestamp и quality; порядок и поведение при сбоях определены тестами.
- Alarm ack не сбрасывает физическое condition.
- Schedule evaluator покрывает timezone, DST, exceptions и границы периодов.
- Crash/restart/recovery/retention проверены.
- CI Linux/Windows зелёный на точном SHA.

## Источники
- docs/NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md
- docs/NIAGARA_MODULE_EVIDENCE_REGISTER_RU.md
- Niagara evidence: history-rt/ux/wb, alarm-rt/ux/wb, alarm-se, schedule-rt/ux/wb, chart-rt/wb, dashboard-rt/ux/wb.
- chart-ux не предоставлен; не предполагать его наличие.
