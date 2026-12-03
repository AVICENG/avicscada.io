# DEV573 — исправление KNX/IP Tunneling STOP v1 smoke acceptance

**Статус:** SOURCE FIX COMMITTED; NOT YET CI-ACCEPTED  
**Коммит:** `4ae3415be42085cb73ed37025dbf5d52c7a6c3b5`  
**Ветка:** `work/knx-ip-c-worker-dev353`  
**База:** `942bcde30ae4acc0618c22cb19b1163d88442da6`

## Причина

`native-workers/knx-c-worker/src/main.c` реализует STOP v1 как терминальную команду жизненного цикла:
1. Worker закрывает KNX tunnel и выполняет DISCONNECT;
2. отправляет коррелированный `stop_ack` с тем же `lifecycle_attempt_id`;
3. остаётся жив до закрытия Supervisor stdin;
4. после EOF завершает процесс.

Старый `tools/knx_c_worker_tunnel_smoke.py` отправлял `stop` без обязательного payload STOP v1, ожидал обычный `status`, а затем посылал отдельную команду `shutdown`. Это противоречило реальному STOP v1 контракту и могло приводить к чтению из уже закрытого stdout.

## Изменение DEV573

Tunneling smoke теперь:
- отправляет STOP v1 с UUID `lifecycle_attempt_id`;
- проверяет `kind=stop_ack`, `correlation_id` и точное совпадение payload;
- проверяет завершение KNXnet/IP DISCONNECT до подтверждения остановки;
- проверяет, что Worker не завершился до закрытия stdin;
- закрывает stdin как EOF/drain сигнал Supervisor;
- ожидает exit code 0;
- больше не отправляет несуществующую для этого lifecycle команду `shutdown`.

Production Worker STOP semantics не ослаблялись и не менялись.

## Проверки и ограничения

- Исходный diff создан в GitHub на ветке `work/knx-ip-c-worker-dev353`.
- Локальный CMake/CTest, Linux CI и Windows CI в рамках этого изменения не запускались.
- Поэтому статус: **IMPLEMENTED / NOT YET CI-ACCEPTED**.
- Не считать KNX/IP production-ready: остаются Station Runtime authenticated data-plane integration, Rust Supervisor registration/identity fencing, Command Engine path, аппаратная совместимость KNX/IP router и полевые fault/soak проверки.

## Следующий этап

1. Получить Linux и Windows CI результаты для KNX C Worker codec, routing smoke и tunneling smoke.
2. Исправлять только ошибки, подтверждённые конкретными CI логами.
3. После зелёного процесса smoke продолжить интеграцию authenticated Data Plane UDS/Named Pipe и Rust Supervisor, не включая field writes до подключения Station Runtime Command Engine.
