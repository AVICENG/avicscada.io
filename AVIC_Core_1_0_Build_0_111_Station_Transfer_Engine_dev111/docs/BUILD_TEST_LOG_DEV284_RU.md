# DEV284 — BACnet C Worker: IPC negative acceptance

Дата: 28.11.2026  
Ветка: `drivers/bacnet-c-worker-ipc-recovery-dev284`  
База: DEV283 (`6848e95558ffe97de929cdc0610667f539928c36`)

## Что сделано

1. Добавлен `tools/bacnet_c_worker_ipc_negative_acceptance.py`.
2. Скрипт запускает настоящий native C Worker отдельным процессом, выполняет корректный IPC initialize, затем подаёт по одному враждебному сообщению и проверяет fail-closed завершение процесса.
3. Добавлены 11 негативных сценариев:
   - чужой worker_id;
   - чужой installation_id;
   - чужой project_id;
   - чужой station_id;
   - чужой driver_instance_id;
   - устаревшее generation;
   - повтор sequence;
   - некорректный message UUID;
   - oversized frame;
   - повреждённый JSON;
   - повторяющийся JSON key.
4. Негативная приёмка подключена к Linux и Windows UCRT64 native C Worker jobs, а также к Linux ASan/UBSan/LeakSanitizer job.
5. Исправлена регрессионная BACnet adapter fixture: точка типа `binary-input` теперь привязана к BACnet Binary Input Object Type 3, а не Analog Input Object Type 0. Проверка типовой совместимости не ослаблялась.

## Предварительная проверка DEV283

Для commit `6848e95558ffe97de929cdc0610667f539928c36` CI подтвердил:
- BACnet C Worker native build Linux — success;
- BACnet C Worker native build Windows UCRT64 — success;
- BACnet C Worker ASan/UBSan/LeakSanitizer — success;
- фактический C Worker ReadProperty ACK против Steve Karg `bacserv` — success;
- фактический C Worker BACnet Error против `bacserv` — success;
- IPC lifecycle smoke на Linux и Windows — success.

На момент составления журнала общий workflow ещё выполнял Windows Python matrix jobs; полный итоговый статус всего workflow не зафиксирован.

## Статус DEV284

- Изменения записаны в GitHub.
- Локальный запуск в этой сессии не выполнялся.
- Негативные IPC сценарии ещё не подтверждены CI на текущем commit.
- Автоматическое восстановление Worker с bounded backoff и generation fencing остаётся отдельной задачей следующего этапа.
- Проверка на физическом BACnet контроллере и длительный сетевой soak остаются открытыми.

## Приёмочное правило

Worker должен закрывать IPC сессию при нарушении scope, worker identity, generation, sequence или framing. Ни один некорректный ответ не может быть опубликован в Point Runtime. BACnet C Worker остаётся read-only; никакой автоматический повтор операций записи не допускается.
