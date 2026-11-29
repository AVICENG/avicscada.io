# DEV333 — аудит отказоустойчивости C Worker и текущей интеграции

Дата: 29.11.2026
База: DEV332 / DEV331

## Цель

Проверить фактические границы восстановления C BACnet, C Modbus и C MQTT, не приписывая протоколам одинаковую модель отказа. Этот документ фиксирует текущую реализацию и план миграции к единому Rust Supervisor.

## Текущее состояние владения процессами

### Критическое архитектурное расхождение

Python `NativeDriverWorker` создаёт процессы через `subprocess.Popen`, выполняет initialize/configure/start, читает stdout/stderr, применяет таймауты IPC и завершает процесс. Он является фактическим владельцем жизненного цикла C Worker.

BACnet C adapter и MQTT C adapter импортируют и создают `NativeDriverWorker`. Modbus TCP/RTU через `NativeWorkerPointAdapter` также использует этот механизм. Следовательно, Rust Supervisor пока не является владельцем реальных C Worker в рабочем DriverManager.

**Решение:** миграция выполняется по одному типу драйвера за раз. До подтверждения parity и E2E нельзя удалять Python process owner, нельзя одновременно запускать Rust и Python владельцев одного Worker и нельзя вводить автоматический fallback на Python.

## C BACnet/IP Worker

Наблюдения по `native-workers/bacnet-c-worker/src/main.c`:

- IPC initialize проверяет installation/project/station/driver/worker scope и generation.
- Команды обрабатываются последовательно из stdin.
- `start_stack()` инициализирует BACnet datalink; ответ RUNNING означает успешную инициализацию datalink, но не подтверждает доступность конкретного контроллера.
- Чтение ReadProperty выполняет ограниченный цикл ожидания ответа; timeout/TSM failure возвращается как ошибка операции.
- В текущем процессе нет отдельного долговременного reconnect state machine для восстановления datalink после изменения интерфейса/потери локального UDP bind.
- Завершение/ошибка IPC останавливает datalink и завершает процесс.

Требуемое поведение:
1. Разделять Worker process health, BACnet datalink health и состояние каждого удалённого Device.
2. Потеря одного контроллера должна ухудшать только его точки/устройство, не весь Worker и не соседние драйверы.
3. Потеря локального интерфейса/datalink должна приводить к контролируемому повторному открытию транспорта с bounded backoff.
4. После восстановления сети — заново проверить datalink, устройства и актуальные значения; старые GOOD не сохранять.
5. Не повторять автоматически команды записи. В текущем BACnet C Worker запись отключена; это ограничение должно сохраняться.

## C Modbus TCP/RTU Worker

Наблюдения:
- Modbus TCP/RTU выбирает только C engine через DriverManager.
- Реальный процесс пока запускается через Python `NativeDriverWorker`.
- C Worker выполняет protocol I/O; Python адаптер отвечает за bindings, преобразование значений и публикацию в Point Runtime.
- Процессная отказоустойчивость пока находится в Python, а не Rust Supervisor.

Требуемое поведение:
1. Различать отказ TCP-соединения конкретного Unit/endpoint и отказ самого Worker.
2. TCP reconnect выполняется ограниченно и с backoff; RTU должен учитывать эксклюзивную аренду serial port и не открывать второй дескриптор поверх первого.
3. Повторное подключение должно заново проверять endpoint/Unit и перечитывать фактические значения.
4. Ошибка одного Unit ID не должна приводить к остановке всей RTU-шины, если транспорт и остальные устройства доступны.
5. Никакого replay устаревших write-команд; текущий C режим остаётся read-only.

## C MQTT Worker

Наблюдения:
- Paho MQTT C Worker включает `automaticReconnect` с интервалом 1..30 секунд.
- Состояния broker connected/disconnected публикуются как status events.
- MQTT adapter помечает точки BAD_COMMUNICATION при отключении брокера.
- Python MQTT adapter имеет собственный поток диагностики и restart policy для падения/зависания процесса.
- В итоге одновременно существуют две политики восстановления: reconnect внутри Paho и process restart в Python adapter. Это допустимо для разных уровней отказа, но их границы и общий health contract должны быть явными.
- Текущая конфигурация DriverManager ограничивает C MQTT anonymous MQTT 3.1.1; TLS/credentials отключены до безопасной передачи секретов.

Требуемое поведение:
1. Broker disconnect не должен перезапускать исправный C Worker, если Paho продолжает reconnect.
2. Process/IPC failure должен передаваться единому Rust Supervisor.
3. После reconnect нужно подтвердить повторные подписки и получение свежих сообщений; старые значения не объявлять GOOD только из-за TCP/MQTT connected.
4. Проверить Clean Session semantics и повторную подписку после reconnect; восстановление соединения само по себе не доказывает восстановление всех subscriptions.
5. Сохранить bounded event queue; overflow — процессный fault с изоляцией Worker.

## Целевая модель единого восстановления

| Уровень | Ответственный |
|---|---|
| ОС / автозапуск Supervisor | Windows Service / systemd |
| Процесс C Worker, kill/restart, process watchdog | Rust Supervisor |
| IPC identity, READY, heartbeat, fencing | Rust Supervisor + C Worker contract |
| BACnet datalink / Modbus socket или serial / MQTT broker session | Соответствующий C Worker |
| Device/Unit/broker/topic состояние и Point Quality | Python AVIC Core |
| История, WAL, конфигурация и резервные копии | Core storage / Recovery subsystem |
| Локальные защитные алгоритмы | Контроллеры и защитная автоматика |

## Обязательный единый контракт C Worker

- initialize — только установление IPC-сессии и проверка scope/generation.
- configure — проверенная конфигурация, без секретов в argv/environment/logs.
- READY — отдельное сообщение после фактической инициализации runtime, содержит protocol version, worker version, capabilities, configuration digest, identity и generation.
- heartbeat — периодический event с монотонным sequence и progress/health counters.
- status — process/runtime readiness отдельно от protocol connectivity и per-device health.
- fault — типизированная причина (process, transport, protocol, security, resource, queue overflow).
- shutdown — bounded graceful shutdown, затем process containment kill при превышении срока.

READY/heartbeat должны быть частью общего IPC контракта и не реализовываться как отдельные несовместимые расширения каждого драйвера.

## Последовательность миграции

1. Устранить конкурирующие recovery paths в Rust Supervisor (DEV332 findings).
2. Реализовать единый IPC READY/heartbeat и классификацию отказов.
3. Подключить тестовый C fixture к Rust Supervisor end-to-end.
4. Перевести C Modbus Worker в Rust ownership, проверить TCP и RTU, включая serial lease.
5. Перевести C BACnet Worker, проверить изоляцию контроллеров и datalink recovery.
6. Перевести C MQTT Worker, согласовать Paho reconnect и Supervisor process recovery.
7. Сравнить все три драйвера с текущими Python acceptance tests и аппаратными тестами.
8. Только после подтверждённой parity удалить Python process ownership для каждого мигрированного драйвера отдельно.

## Запреты

- Не запускать один C Worker одновременно через Python и Rust.
- Не добавлять скрытый Python fallback при недоступности Supervisor.
- Не считать process alive или broker connected достаточным признаком READY/GOOD.
- Не перезапускать BACnet/Modbus Worker из-за отказа одного удалённого устройства.
- Не терять quality transitions и не публиковать stale GOOD после обрыва связи.
- Не повторять автоматически старые команды управления после восстановления.

## Граница готовности

Это аудит текущего кода и целевой контракт. Rust Supervisor пока не владеет рабочими C BACnet/Modbus/MQTT процессами; READY/heartbeat и полноценное восстановление сетевых сессий ещё не завершены. Аппаратная приёмка и длительные испытания обязательны.
