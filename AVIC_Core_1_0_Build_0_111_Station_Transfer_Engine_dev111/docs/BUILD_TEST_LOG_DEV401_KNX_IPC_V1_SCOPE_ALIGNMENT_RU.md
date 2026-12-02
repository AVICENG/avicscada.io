# DEV401 — KNX C Worker: выравнивание с общим IPC v1

## Цель

Устранить несовместимость KNX C Worker с единственным строгим envelope `avic.driver.ipc v1`. Supervisor сериализует стандартные 14 полей; KNX ранее требовал дополнительные поля верхнего уровня `artifact_id`, `session_id`, `epoch`, `control_revision`. Такой Worker не мог пройти строгий парсер Supervisor.

## Решение

KNX C Worker теперь принимает и проверяет только общий immutable scope:
- `installation_id`
- `project_id`
- `station_id`
- `driver_instance_id`
- `worker_id`
- `generation`

Generation — единственный lifecycle fencing counter на wire v1. Все команды после initialize должны совпадать с исходным scope и Generation; sequence остаётся строго возрастающим. Отдельные KNX-only `epoch` и `session_id` не вводятся: процессная идентичность проверяется Supervisor на уровне ОС, а сообщения старого запуска ограждаются Generation + Worker scope.

`artifact_id` не является дополнительным полем IPC envelope. Проверка доверия пакета/исполняемого файла выполняется Supervisor по доверенному launch descriptor и ожидаемому package/executable identity до допуска Worker. Развёрнутый Artifact ID должен быть связан control plane с Generation; изменение артефакта/конфигурации требует новой Generation, а не скрытого KNX-only поля.

`control_revision` не является независимым wire fence v1. KNX Worker не поддерживает live config revision mutation: изменение конфигурации выполняется через новый lifecycle/deployment Generation. Это исключает ложное впечатление, что Supervisor уже передаёт и валидирует revision, которой нет в общем контракте.

В телеметрии удалены неподтверждённые KNX-only metadata `epoch`, `artifact_id`, `session_id`, `control_revision`. Сохраняются `worker_id`, `driver_instance_id` и `generation`, а верхний envelope остаётся общим.

## Изменения

- `native-workers/knx-c-worker/src/main.c`: упрощены `copy_scope` и `scope_matches` до общего IPC v1 scope + Generation; удалены private scope fields из Worker state и telegram payload.
- `tools/knx_c_worker_smoke.py`: scope fixture теперь точно соответствует 14-полевому общему envelope; stale-scope проверки охватывают Generation и каждый immutable scope identifier.
- `.github/workflows/architecture-gate.yml`: заменены проверки KNX-only scope markers на проверки общего scope и Generation; smoke gate требует стандартные поля.
- STOP v1 DEV400 остаётся: точный ACK/correlation/attempt и ожидание EOF от Supervisor.

## Архитектурные ограничения

Это выравнивание Host Control IPC, не реализация Worker Data Plane. KNX Worker всё ещё не принят до доказательства:
1. запуска через реальный Rust Supervisor с тем же общим envelope;
2. direct binary Worker Data Plane v1 в Rust Station Runtime;
3. containment/identity/STOP fault injection на Windows и Linux;
4. аппаратной KNX/IP routing/tunneling приёмки и длительного soak;
5. CI на точном HEAD.

## Проверки и статус

- Статический повторный просмотр изменённых исходников: private top-level `artifact_id/session_id/epoch/control_revision` больше не требуются; `copy_scope` и `scope_matches` используют только общий immutable scope + Generation.
- Smoke acceptance обновлён, но здесь локально не исполнялся.
- Architecture Gate и KNX Linux/Windows/sanitizer CI должны быть проверены по точному commit SHA. До завершения CI никакие тесты не объявляются прошедшими.
- Статус KNX: **не production-ready / не operationally accepted**.
