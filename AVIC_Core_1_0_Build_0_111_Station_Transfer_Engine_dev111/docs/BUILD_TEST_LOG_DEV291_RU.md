# DEV291 — MQTT C Worker: восстановление и fencing

Дата: 29.11.2026  
Ветка: `drivers/mqtt-c-worker-recovery-dev291`  
База: DEV290, журнал CI run `46230861124` — 25/25 jobs success

## Цель

Устранить дефекты жизненного цикла MQTT C Worker, выявленные при аудите существующего Paho C Worker. Протокольный обмен остаётся в C; Python отвечает только за IPC supervisor, маршрутизацию событий и Point Runtime.

## Найденные проблемы

1. IPC reader failure при живом процессе не инициировал восстановление: цикл видел `process_alive=true`, продолжал вызывать `next_event` и не переходил к restart.
2. При ошибке запуска нового Worker Adapter пытался закрыть процесс, но не проверял, подтверждено ли завершение. Следующая попытка могла запустить второй процесс.
3. Ошибка health probe могла оставить живой процесс без корректного fencing.
4. Backoff мог бесконечно переносить срок перезапуска при повторном обнаружении отказа; отсутствовал circuit breaker.

## Изменения DEV291

- Добавлен fail-closed helper проверки процесса: если diagnostics отсутствует, падает или не подтверждает `process_alive=false`, процесс считается потенциально живым.
- IPC reader failure и ошибка health probe теперь переводят Worker в путь восстановления, даже если ОС-процесс ещё жив.
- Исправлено starvation retry deadline: наступивший срок восстановления сначала исполняется, а не сдвигается очередным backoff.
- Старый Worker закрывается и проверяется до создания следующего поколения.
- Неудачный candidate Worker сохраняется как orphan, если завершение процесса не подтверждено; новый Worker не запускается, пока orphan потенциально жив.
- Ошибки старта и остановки не скрывают незавершённые процессы; shutdown повторно пытается закрыть orphan handles.
- Добавлен circuit breaker: не более шести последовательных попыток в одном цикле восстановления, затем пауза 300 секунд перед пробной попыткой. Успешный запуск сбрасывает счётчик и breaker.
- Диагностика показывает reader failure, orphan count, состояние breaker и оставшееся время паузы.
- Добавлены тесты: восстановление после IPC reader failure при живом процессе; fencing orphan после failed start; открытие circuit breaker после исчерпания попыток.

## Тестирование

- Добавлены регрессионные тесты в `tests/test_mqtt_c_worker_adapter_dev265.py`.
- Полный GitHub Actions для DEV291 ещё не запускался/не завершён на момент записи журнала.
- Локальные pytest/CMake в этой сессии не запускались.
- Аппаратная/длительная broker soak-приёмка не проводилась.

## Критерии приёмки

- Linux и Windows C Worker build без регрессий.
- MQTT round-trip и broker restart/resubscribe через Mosquitto на Linux и Windows.
- IPC reader failure при живом Worker приводит к одному новому поколению только после подтверждённого завершения старого процесса.
- Failed candidate, который нельзя подтвердить завершённым, остаётся fenced; второй процесс не запускается.
- Circuit breaker ограничивает быстрые повторные попытки.
- Все опубликованные значения проходят через Point Runtime; MQTT остаётся read-only, никаких publish/write команд в AVIC не добавлено.

## Статус

**DEV291 — в разработке, CI pending.** Не считать MQTT production-ready: TLS и безопасная передача credentials через SecretStore, queue-overflow fault injection, soak и аппаратная приёмка остаются отдельными задачами.


## Результат CI run 46232240381 и исправление

Первый полный CI DEV291 завершился с 6 ошибками Python full-suite (Linux и Windows, Python 3.11–3.13); все нативные BACnet, Modbus, MQTT C Worker и OPC UA probe jobs завершились успешно.

Единственная причина Python-падений — регрессия в тесте `test_mqtt_failed_restart_retains_live_orphan_and_withholds_next_generation`: после помещения не завершившегося candidate в orphan list последующие health polls перезаписывали подробную причину отказа общим сообщением `MQTT Worker process exited or was fenced`. Это была ошибка сохранения диагностики во время активного backoff, а не отказ C Worker или сетевого обмена.

Исправление в `mqtt_c_worker_adapter.py`:
- проверка активного `_next_restart_at` выполняется до изменения `_last_restart_error` и состояния соединения;
- пока действует backoff, повторные наблюдения не перезаписывают исходную actionable-причину отказа;
- после истечения backoff новая попытка может сформировать новую причину и новый интервал восстановления.

Коммит исправления: `231d8fe7720b4b441cc0862c8c606f879bbdeed7`.

Проверка после исправления ещё не выполнена. Требуется повторный полный CI на обновлённом head; до него DEV291 остаётся **не принят**.


## DEV291.4 — атомарная публикация orphan diagnostics

- Повторный CI выявил race в диагностике MQTT recovery: orphan candidate добавлялся в список до записи подробной причины отказа. Другой поток мог увидеть orphaned_worker_count=1 вместе со старой общей причиной process exit.
- Подробная причина candidate termination unconfirmed теперь публикуется до увеличения orphan count. _schedule_restart сохраняет backoff и quality transition; при активном backoff уже установленная причина не теряется.
- Существующий regression test проверяет согласованность диагностики после появления orphan; полный Python matrix должен быть повторно запущен.
