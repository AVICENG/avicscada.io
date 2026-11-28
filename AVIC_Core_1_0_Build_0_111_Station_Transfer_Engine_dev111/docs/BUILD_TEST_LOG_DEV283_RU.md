# DEV283 — BACnet C Worker: разделение UDP endpoint и simulator acceptance

Дата: 28.11.2026  
Ветка: `drivers/bacnet-c-worker-acceptance-dev283`  
База: DEV282 (`96cfaefdd543bd6317583caecd8a1c01ad8a3b07`)

## Найденный дефект архитектуры

При подготовке интеграционного теста с реальным BACnet/IP simulator обнаружено, что C Worker использовал один параметр `port` одновременно как локальный UDP bind port и как удалённый порт контроллера. Для типичного BACnet/IP устройства это создаёт конфликт: simulator/controller уже слушает UDP 47808, а клиентский Worker также пытается занять тот же порт. Smoke-test скрывал проблему, потому что задавал один и тот же свободный порт и локально, и удалённо.

Это блокирующий дефект для реальной связи, поэтому исправлен до добавления simulator acceptance.

## Изменения

1. C Worker теперь хранит раздельно:
   - `port` — удалённый UDP порт BACnet/IP устройства;
   - `local_port` — локальный UDP порт AVIC Worker.
2. BACnet Stack инициализируется на `local_port`, а ReadProperty адресуется на удалённый `host:port`.
3. Adapter выделяет отдельный свободный локальный UDP порт каждому процессу Worker; группировка по удалённому endpoint + Device Instance сохранена.
4. IPC lifecycle smoke-test обновлён под новый контракт.
5. Добавлен `tools/bacnet_c_worker_simulator_integration.py`: запускает upstream Steve Karg `bacserv`, поднимает фактический AVIC C Worker через IPC, проверяет ReadProperty ACK на Device Object_Name и BACnet Error на неподдерживаемом property 511.
6. В Linux CI добавлена сборка upstream simulator и интеграционный запуск именно C Worker, а не только отдельного диагностического probe.
7. В adapter tests добавлены проверки назначения локальных UDP портов разным Worker.

## Исправления после первого CI запуска

Первый CI запуск DEV283 обнаружил две ошибки тестовых данных, а не компилятора:

1. BACnet Double application tag в fixture был записан неверно: длина 8 байт кодируется расширенным LVT (`0x55 0x08`), а не `0x58`. Исправлено в `tests/test_value_codec.c`.
2. Adapter regression fixture передавал Boolean в точку `analog-input`, из-за чего Point Runtime корректно выставлял BAD_COMMUNICATION. Вторая точка теперь имеет тип `binary-input`; проверка соответствия типа значения типу точки сохранена.

## Проверки и статус

- Код и workflow обновлены в GitHub.
- Локальный C/Python запуск в этой сессии не выполнялся.
- Новый CI для DEV283 должен подтвердить native build, CTest, Windows/Linux IPC lifecycle, Python regression, sanitizers и фактический BACnet ACK/Error.
- До завершения этого CI реализация не считается проверенной.
- Физический BACnet контроллер и длительный сетевой soak ещё не проверялись.

## Оставшиеся задачи DEV283

- IPC negative acceptance: replay/out-of-order sequence, чужой worker_id/scope, stale generation, malformed JSON/frame и oversized frame.
- Проверить безопасное поведение при занятости выбранного локального UDP порта и повторном запуске Worker.
- Подтвердить ACK/Error на Linux simulator; затем провести аппаратную проверку с существующим контроллером.
- Реализовать bounded restart/backoff и generation fencing на стороне супервизора; не повторять операции записи (C Worker остаётся read-only).

## Приёмочное правило

Нельзя включать C engine по умолчанию и нельзя объявлять BACnet C Worker промышленно готовым до зелёного CI, проверки реального контроллера, корректного качества точек и подтверждённого восстановления процесса.
