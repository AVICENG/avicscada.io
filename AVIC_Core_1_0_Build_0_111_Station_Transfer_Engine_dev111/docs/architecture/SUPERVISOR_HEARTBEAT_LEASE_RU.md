# AVIC Supervisor — heartbeat/lease для native Worker

Дата: 29.11.2026

## Назначение

Heartbeat нужен для обнаружения процесса, который формально существует, но перестал обрабатывать IPC. Проверка PID сама по себе не доказывает работоспособность Worker.

## Политика DEV334

- Startup deadline до READY: 10 секунд по умолчанию; допустимый диапазон 250 мс..300 секунд.
- Если READY не получен до deadline, процесс изолируется и проходит ограниченное восстановление. READY, пришедший после deadline, отвергается и ведёт к quarantine.
- Heartbeat отправляется только после успешного READY.
- Период по умолчанию: 5 секунд.
- Response lease по умолчанию: 15 секунд.
- Минимальный интервал: 250 мс; максимальный: 60 секунд.
- Lease должен быть больше интервала и не превышать 300 секунд.
- Ping отправляется, только когда у Worker нет других незавершённых запросов; длительная операция уже контролируется собственным response deadline.
- Ping — обычный IPC v1 envelope с trusted scope, active generation, монотонным sequence, UUID message_id и UTC timestamp.
- Pong обязан иметь correlation_id исходного ping, активный scope/generation и следующий входящий sequence.
- Непарный, повторный или неверно коррелированный pong считается IPC fault.
- Истечение lease или startup deadline оставляет отказ на независимый watchdog: процесс изолируется, старые запросы очищаются, generation увеличивается и запускается ограниченная политика восстановления. Единственный spawn path — `watchdog_tick()`; ручной `restart_if_exited()` только планирует backoff.

## Единая Recovery Policy

- Process exit, response timeout, startup timeout и resource exhaustion классифицируются как bounded restart.
- Transport unavailable классифицируется как Degraded; конкретное reconnect состояние принадлежит протокольному C Worker.
- Protocol/security violation и malformed IPC framing переводят Worker в Quarantined без автоматического retry.
- Operator stop остаётся остановкой, а не аварийным restart.
- Spawn публикуется как `ProcessSpawned`, не как `Restarted`; Worker остаётся `Starting` до нового READY.

## C Worker

BACnet, Modbus и MQTT C Workers отвечают `pong` на `ping`. Это отдельная команда IPC, не требующая запуска field protocol session. Legacy Python клиент не отправляет ping, поэтому прежний режим не меняется.

## Ограничения

- Heartbeat не запускается до READY; startup deadline и автоповтор initialize/configure/start после рестарта остаются следующими задачами.
- Если Worker занят незавершённым запросом, вместо ping действует deadline этого запроса.
- Watchdog остаётся периодическим API-шагом; автономный daemon/service и защищённый Control API ещё не реализованы.
- Heartbeat доказывает IPC responsiveness, а не доступность контроллера/сети. Состояние протокола и точки определяется отдельными diagnostics/read operations и quality model.
- Не заменяет локальные защитные функции контроллера и не должен инициировать повтор старых команд.

## Следующие работы

1. Startup deadline до READY.
2. Core reattach и безопасная повторная отправка initialize/configure/start после нового generation.
3. Независимый daemon loop, Windows Service/systemd и защищённый Control API.
4. Fault injection: зависание Worker, разрыв IPC, сетевой timeout, задержанный/дублированный pong, восстановление после длительного простоя.
