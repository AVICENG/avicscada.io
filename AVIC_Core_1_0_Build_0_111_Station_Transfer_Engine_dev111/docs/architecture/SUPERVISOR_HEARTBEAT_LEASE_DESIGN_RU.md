# DEV336 — Heartbeat lease: архитектура и collision audit

Дата: 29.11.2026  
Ветка: `runtime/heartbeat-lease-design-dev336`  
База: DEV335, commit `63c0571611b3262e1d01bcdfa7e66e7ec84faa3f`.

## Цель

Обнаруживать зависание C Worker после успешного READY, даже если нет обычных незавершённых запросов. Heartbeat подтверждает только отзывчивость процесса и его основного IPC command loop. Он не подтверждает доступность BACnet/Modbus/MQTT устройства и не заменяет device health/quality.

## Найденная коллизия: два потенциальных потребителя входящего IPC

Текущая схема:
- stdout reader thread читает кадры и кладёт их в bounded inbound channel;
- `receive_frame()` забирает кадры, валидирует envelope/scope/generation/sequence/correlation;
- `watchdog_tick()` проверяет процесс, startup deadline и outstanding deadlines, но не владеет входящими кадрами.

Если heartbeat будет отправляться из watchdog, а ACK останется в inbound channel до вызова `receive_frame()`, lease истечёт даже при исправном Worker. Если watchdog и внешний клиент начнут читать один Receiver, появится конкуренция потребителей и недетерминированная маршрутизация.

### Обязательное архитектурное решение

Supervisor должен стать единственным владельцем входящего IPC потока:
1. stdout reader остаётся единственным владельцем pipe и публикует кадры в ограниченную очередь.
2. Supervisor control loop неблокирующе извлекает кадры, выполняет строгую проверку framing, envelope, trusted scope, generation, sequence и correlation.
3. Валидированные ответы маршрутизируются в bounded response/event mailbox; события и ответы не должны конкурировать с watchdog за один Receiver.
4. Ошибки framing, identity, generation, sequence и неизвестная correlation остаются fail-closed; protocol/security violations переводят Worker в Quarantined.
5. Overflow любого критического mailbox изолирует только соответствующий Worker. Нельзя блокировать watchdog на медленном потребителе.

Пока этот единый путь не реализован, автоматический heartbeat не включать.

## Общий IPC heartbeat contract

Для BACnet, Modbus и MQTT использовать один протокольный IPC механизм:
- request kind: `heartbeat`;
- response kind: `heartbeat_ack`;
- response correlation_id строго равен message_id запроса;
- обычные IPC envelope поля, trusted scope, generation и монотонная sequence обязательны;
- payload минимальный и строгий: версия heartbeat и echo nonce/sequence; никаких сетевых адресов, credentials или данных оборудования;
- ответ учитывается только после полной проверки envelope и correlation;
- старый ACK, ACK другой generation или неизвестная correlation не продлевают lease.

Начальные внутренние параметры для испытаний:
- период heartbeat: 5 секунд;
- lease/deadline: 15 секунд;
- все измерения — монотонным временем;
- не более одного outstanding heartbeat на Worker;
- heartbeat использует уже существующие bounded outbound/inbound queues и correlation registry;
- heartbeat не должен вытеснять критические команды/ответы или нарушать их deadlines.

Значения должны быть конфигурируемыми позже с жёсткими безопасными пределами. Это не обещание сетевой задержки устройства.

## Где обрабатывать heartbeat в C Worker

Heartbeat ACK должен формироваться основным IPC command loop, а не отдельным независимым heartbeat thread:
- BACnet и Modbus main loops обрабатывают команды последовательно; блокирующий протокольный вызов задержит ACK. Это намеренно: зависший основной Worker loop должен потерять lease.
- MQTT callback/writer thread не может самостоятельно продлевать lease. Он может продолжать сетевые callback-и, но heartbeat подтверждается только главным IPC loop.
- Heartbeat разрешён только после успешного initialize/READY; до READY действует отдельный startup deadline.
- Heartbeat не выполняет сетевой запрос к контроллеру, не меняет point quality и не выдаёт GOOD.
- Rust scheduler отправляет heartbeat только когда нет обычных outstanding requests. Во время допустимой длительной protocol operation (например, BACnet ReadProperty с timeout до 30 s) отзывчивость контролируется её собственным response deadline; 15-секундный heartbeat lease не должен прерывать штатную операцию.
- После завершения обычного request heartbeat scheduler возобновляет проверку IPC responsiveness. Heartbeat ACK, отправленный до следующей команды, принимается общим inbound dispatcher.

Так мы различаем:
1. процесс жив;
2. основной IPC loop отзывчив;
3. драйверная сессия/transport исправна;
4. конкретное устройство доступно;
5. данные точки имеют достоверное качество.

## Recovery semantics

- Истечение heartbeat lease после READY: `WorkerFailureClass::HeartbeatTimeout` → единый watchdog recovery path → terminate process tree → bounded backoff → новая generation → новый initialize/READY.
- Потеря устройства/сети при отвечающем Worker не должна вызывать рестарт процесса только из-за COMM_LOST. Это отдельный transport/device recovery путь.
- После рестарта старые heartbeat correlation, команды и ACK очищаются. Никакой replay старых команд управления.
- Один Worker timeout не затрагивает соседние Worker.
- Quarantined Worker не перезапускается автоматически.
- Heartbeat не должен маскировать зависание: запрещено отвечать из независимого thread, пока основной IPC loop остановлен.

## Тестовая матрица DEV336 implementation

1. READY Worker регулярно отвечает на heartbeat; lease обновляется.
2. Процесс жив, но основной IPC loop завис после READY: lease истекает, процессное дерево изолируется, Worker уходит в Backoff.
3. Зависание одного Worker не затрагивает соседний.
4. Поздний ACK после timeout не восстанавливает старую generation.
5. ACK с неверной correlation, scope, sequence или generation не продлевает lease.
6. Потеря BACnet/Modbus/MQTT устройства при отзывчивом IPC не вызывает heartbeat restart.
7. Перегрузка inbound/outbound queue остаётся bounded и fail-closed.
8. Задержки планировщика и короткие pauses не дают ложного timeout при допустимой lease.
9. Повторный старт получает новую generation и новый heartbeat correlation.
10. Long soak: отсутствие утечки потоков, памяти, mailbox и незавершённых correlation.

## Критерии завершения

DEV336 implementation нельзя считать завершённым, пока:
- единый Supervisor inbound dispatcher не устранил конкуренцию потребителей;
- heartbeat реализован во всех трёх C Workers;
- Rust watchdog действительно отправляет heartbeat и самостоятельно принимает/проверяет ACK;
- тесты зависшего после READY процесса проходят на Linux и Windows;
- полный AVIC Core CI и native C worker CI проходят.

## Текущая реализация и ограничения

Это архитектурный аудит и решение по контракту, а не реализация heartbeat. В DEV335 heartbeat отсутствует. Текущий Python `NativeDriverWorker` по-прежнему владеет реальными C Worker процессами; Rust Supervisor пока не интегрирован в DriverManager. Не заявлять production readiness.


## DEV338 — реализация heartbeat в C Workers

В трёх C Workers добавлен общий IPC command contract:
- request: `kind=heartbeat`, payload `{heartbeat_version: 1, nonce: <1..64 ASCII chars [A-Za-z0-9_-]>}`;
- response: `kind=heartbeat_ack`, correlation_id равен message_id запроса, payload echo `heartbeat_version` и nonce;
- обработка выполняется главным IPC command loop каждого процесса, а не отдельным heartbeat thread;
- heartbeat разрешён только после успешного Supervisor READY negotiation (`handshake_version=1` и допустимый catalog driver_id);
- legacy Python initialize не включает heartbeat и не получает ложное подтверждение;
- heartbeat не выполняет сетевые операции к контроллеру/брокеру, не меняет point quality и не подтверждает доступность устройства.

Реализация DEV338 пока только на стороне C Workers и smoke tests. Rust Supervisor ещё не формирует heartbeat request, не планирует период и не ведёт lease. Поэтому end-to-end heartbeat пока НЕ включён.
