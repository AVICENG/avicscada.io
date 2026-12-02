# BACnet Discovery — C Worker contract (DEV412)

Дата: 2026-12-02  
Статус: ARCHITECTURE LOCKED / IMPLEMENTATION IN PROGRESS  
Основание: пользовательское решение — BACnet protocol execution and discovery are C-only; legacy Python Discovery is not an execution path.

## 1. Нормативное решение

Старый Python Discovery не переносится как Python-протокольный сервис и не остаётся fallback. Для BACnet запрещены Python Who-Is/I-Am transport, разбор BACnet APDU/NPDU/BVLC, BACnet address cache, retry/polling и protocol discovery state machine.

Python AVIC Core может только:
- инициировать инженерную операцию Discovery через существующую управляющую границу;
- показывать кандидатов, прогресс и диагностику;
- выполнять preview, RBAC/license/audit checks и подтверждённый импорт в объектную модель.

Любое BACnet protocol I/O выполняется отдельными C Workers.

## 2. Разделение transport workers

### BACnet/IP C Worker

- Отдельный процесс и отдельный бинарник.
- Who-Is request с ограниченным диапазоном Device Instance.
- Приём I-Am через BACnet Stack hook/handler.
- Извлечение только протокольно подтверждённых полей: Device Instance, source network/address, max APDU, segmentation capability, vendor identifier.
- Неизвестные manufacturer/model/name не угадываются. Они остаются unknown до успешного чтения соответствующих Device Object properties.
- Ограниченная таблица результатов, дедупликация по generation + network + device instance + source address, ограничение количества ответов и общий monotonic deadline.
- Повторный Who-Is ограничен политикой; никакого бесконечного scan loop.
- Конфликты одинакового Device Instance с разными source addresses показываются как конфликтующие кандидаты, не схлопываются молча.
- Discovery не выполняет автоматический импорт.

### BACnet MS/TP C Worker

- Отдельный процесс, отдельный бинарник и отдельный discovery FSM.
- Обнаружение только после одобрения лицензии upstream FSM/стека и реализации AVIC RS-485 HAL.
- MAC/token/poll-for-master state machine и serial timing принадлежат этому C Worker.
- Нельзя переиспользовать BACnet/IP broadcast transport или смешивать IP и MS/TP discovery state.
- До SerialLease, Supervisor lifecycle, Data Plane ingress и физической RS-485 проверки Worker остаётся fail-closed.

## 3. IPC события

Discovery результаты публикуются как bounded asynchronous events через `avic.driver.ipc` v1 с точным installation/project/station/driver/worker scope, generation, sequence и message_id.

Нормативная логическая форма события `device_discovered`:
- `protocol`: `bacnet-ip` или `bacnet-mstp`;
- `device_instance`: подтверждённый BACnet Device Object Instance;
- `source_network` и `source_address`: исходные адресные данные;
- `max_apdu`, `segmentation`, `vendor_id`: только если присутствуют в I-Am;
- `evidence`: поле → источник (I-Am, ReadProperty ACK, локальный интерфейс/RS-485);
- `confidence`: confirmed / unknown; inferred не повышается до confirmed без прямого протокольного доказательства;
- `observed_at`: время получения worker;
- `diagnostics`: ограниченный код/контекст без секретов.

События старой generation, повторные event_id, невалидные поля, чужой scope и переполнение очереди обрабатываются согласно SDK: не публиковать stale data; потерю/переполнение отражать диагностикой. Worker не имеет доступа к Core DB и не создаёт постоянные Device/Point.

## 4. Безопасность и ограничение ресурсов

- Строгие allowlist schemas для `discover` payload; никакого произвольного host/interface/command/path от клиента.
- Интерфейс и datalink конфигурация выдаются доверенным immutable profile/Host, а не свободным Python payload.
- Диапазон Device Instance валидируется: 0..4194303, low <= high.
- Жёсткие пределы: scan deadline, max responses, max in-flight reads, max event bytes, bounded queue.
- Никакого silent drop: overflow даёт явный diagnostic/counter и Discovery result становится incomplete.
- Discovery read-only; WriteProperty и любые управляющие BACnet услуги запрещены.
- Stop использует STOP v1, ACK не подменяет подтверждение reap.

## 5. Фазы реализации

1. DEV412: закрепить C-only ownership, event schema, deadlines, duplicate/conflict semantics и migration boundary. Этот документ не является кодовой реализацией Who-Is/I-Am.
2. DEV413: BACnet/IP C Worker Who-Is sender + I-Am receive hook, bounded result table, strict discover schema и C-level tests.
3. DEV414: simulator integration: несколько I-Am, диапазон Device Instance, duplicate, конфликт address, malformed I-Am, timeout, overflow, cancellation/STOP race.
4. DEV415: ReadProperty enrichment отдельными read-only транзакциями с лимитами; vendor/model/name подтверждать только ответами Device Object, не эвристикой.
5. DEV416: IPC event contract tests + Rust Station Runtime ingress; никакого Python protocol parsing.
6. Отдельный трек BACnet MS/TP: approved license → RS-485 HAL → FSM → SerialLease/Host lifecycle → Data Plane → hardware acceptance.

## 6. Migration / запреты

- Старый Python Discovery не вызывается и не используется как fallback.
- Если legacy Python UI/API пока существует, он только проксирует команду и отображает события; не открывает BACnet sockets.
- Удаление старых Python protocol paths производится отдельным миграционным PR после поиска всех call sites и regression tests, чтобы не оставить скрытый fallback.
- Нельзя утверждать «всё Discovery на C» до появления C Who-Is/I-Am implementation и доказательства отсутствия Python BACnet network I/O.

## 7. Критерии приёмки

- BACnet/IP scan выполняется реальным C Worker на pinned BACnet Stack.
- BACnet MS/TP scan выполняется отдельным C Worker на реальном RS-485 transport.
- Положительные и отрицательные tests для диапазона, duplicates, conflicts, malformed frames, timeouts, overflow, cancellation, generation fencing.
- Windows и Linux exact-HEAD CI.
- Supervisor owns lifecycle; Station Runtime receives bounded events; Python Core only previews/imports.
- Device/model/manufacturer evidence provenance preserved.
- До всех ворот оба драйвера остаются NOT ACCEPTED.
