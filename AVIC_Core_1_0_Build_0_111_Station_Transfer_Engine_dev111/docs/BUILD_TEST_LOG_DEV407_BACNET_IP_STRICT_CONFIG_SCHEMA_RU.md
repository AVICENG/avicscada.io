# DEV407 — строгая configure schema для BACnet/IP C Worker

Дата: 2026-12-02  
PR: #124 (Draft)  
Статус: IMPLEMENTED / exact-HEAD CI PENDING

## Изменение

BACnet/IP C Worker теперь принимает в `configure` только точный набор полей:
- `protocol`
- `host`
- `port`
- `local_port`
- `device_instance`
- `timeout_ms`

Любое неизвестное поле приводит к `INVALID_CONFIGURATION`. Существующие проверки типов, диапазонов, IPv4 адреса и секретоподобных ключей сохранены.

## Acceptance

В `tools/bacnet_c_worker_ipc_negative_acceptance.py` добавлены реальные IPC negative cases:
- дополнительное неразрешённое поле;
- строковое значение вместо integer для `timeout_ms`;
- проверка correlation_id у ответа;
- проверка штатного EOF/exit после отклонения конфигурации.

BACnet/IP CI запускает этот acceptance script для Windows UCRT64 и Linux. Linux дополнительно выполняет simulator ReadProperty ACK/Error acceptance и STOP v1.

Architecture Gate требует наличия strict-key validator, его вызова из configure и соответствующих acceptance cases.

## Архитектурная сверка

- BACnet/IP остаётся отдельным C Worker.
- STOP v1 и terminal post-STOP admission fence не изменялись.
- Worker остаётся read-only; command/write path не добавлялся.
- Supervisor остаётся единственным владельцем process lifecycle.
- Worker Data Plane не менялся и не проксируется через Supervisor.
- Rust Host Control dynamic instance registration и direct Station Runtime ingress остаются обязательными блокерами.
- BACnet MS/TP остаётся отдельным неоперационным C foundation и не смешивается с BACnet/IP.

## Тестовый статус

После изменений запущены Architecture Gate, BACnet/IP Linux/Windows, Rust Supervisor, BACnet MS/TP, Worker Data Plane SDK и AVIC Core CI. Результаты exact HEAD должны быть завершены до объявления TESTED. Пока jobs queued/pending — pass не заявляется.

## Оставшиеся ворота

1. Exact-HEAD Linux/Windows CI.
2. Discovery/I-Am event pipeline и корректная корреляция найденных устройств.
3. COV lifecycle, subscription renewal/cancel и lost-notification recovery.
4. ReadPropertyMultiple, segmentation, BBMD/Foreign Device — только в пределах проверенных capabilities.
5. Rust Supervisor lifecycle, Host Control registration, direct Worker Data Plane v1.
6. Hardware BACnet/IP tests, fault injection и soak.

DEV407 укрепляет конфигурационную границу, но не объявляет BACnet/IP production accepted.
