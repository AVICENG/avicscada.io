# DEV331 — периодический Watchdog и неблокирующее восстановление Worker

Дата: 29.11.2026  
Ветка: `runtime/supervisor-watchdog-dev331`  
Статус: реализация и корректировки по ревью внесены; Rust CI ожидается.

## Цель

Независимо от опроса Python Core обнаруживать падение Worker и истечение срока ответа IPC, изолировать неисправный процесс и планировать его индивидуальное восстановление, не блокируя остальные Worker на backoff.

## Изменения

- Добавлен `WorkerSupervisor::watchdog_tick()` — периодический шаг контрольного цикла.
- Обнаруживается завершение процесса Worker.
- Обнаруживается истечение response deadline хотя бы одного незавершённого запроса.
- При отказе завершается process containment, закрываются I/O-потоки, очищаются незавершённые запросы.
- Восстановление планируется через `next_restart_at`; backoff не использует блокирующий sleep.
- Каждый Worker восстанавливается независимо; цикл продолжает обработку остальных Worker.
- Перед запуском нового процесса generation увеличивается; sequence и correlation registry сбрасываются.
- Повторные попытки ограничиваются `RestartPolicy.max_restarts`; после исчерпания бюджета — `FailedLockout`.
- Добавлены события watchdog для обнаружения падения, deadline, назначения backoff, успешного рестарта, ошибки попытки и отказа контроля.
- Добавлены тесты автоматического рестарта упавшего Worker без Core/IPC polling, восстановления после истечения response deadline и передачи timeout recovery от send path к watchdog.
- Исправлена граница ответственности: `send_frame` и IPC reader больше не переводят timeout в постоянный ручной Stop; просроченный запрос остаётся видимым watchdog до изоляции процесса.
- Backoff отсчитывается после завершения очистки старого процесса, а не до неё.
- Добавлена русскоязычная архитектурная спецификация `docs/architecture/SUPERVISOR_RECOVERY_POLICY_RU.md`.

## Проверки

- Изменения отправлены в GitHub; Rust Supervisor CI Linux + Windows ожидается.
- Локальный cargo запуск в этой сессии не выполнялся.
- Полная AVIC Core CI проверяется отдельно от Rust Supervisor CI.

## Ограничения

- Это периодический API-контур, а не уже установленный фоновый сервис: daemon/control loop должен регулярно вызывать `watchdog_tick()`.
- Нет heartbeat/lease, поэтому зависание без незавершённого запроса пока не обнаруживается.
- Authenticated READY, startup deadline, protected Core Control API, Windows Service/systemd, Windows ACL и Python DriverManager migration ещё не реализованы.
- Production readiness не заявляется.

## Решение

DEV331 добавляет неблокирующее планирование восстановления и автоматическую реакцию на завершение Worker/response timeout. Следующий обязательный шаг — READY + heartbeat и интеграция watchdog в автономный daemon loop.
