# DEV335 — Startup deadline и контроль READY

Дата: 29.11.2026  
Ветка: `runtime/startup-deadline-dev335`  
База: DEV334, commit `f77183e659a89aa040025c3c59d7ec5bb77c8891`.

## Цель

Не допускать бесконечного состояния `Starting`, если C Worker завис при запуске, не отвечает или не присылает корректный correlated READY.

## Реализация

1. Добавлен ограниченный startup deadline — 10 секунд от запуска процесса.
2. Таймер устанавливается как при первом старте, так и после каждого watchdog spawn.
3. Только корректный READY, прошедший проверку identity, capabilities, generation, sequence и correlation, снимает startup deadline и переводит Worker в Ready.
4. При истечении срока watchdog изолирует дерево процесса, закрывает I/O, фиксирует `StartupTimedOut`; `WorkerFailureClass::StartupTimeout` классифицируется как `RestartWithBackoff` и проходит через единый bounded recovery path.
5. После повторного запуска Worker снова находится в Starting и обязан пройти новый READY handshake.
6. Добавлен тест: зависший Worker восстанавливается отдельно, соседний Worker не затрагивается и остаётся Starting.

## Инварианты

- Живой PID не означает Ready.
- Отсутствие READY не может длиться бесконечно.
- Тайм-аут одного Worker не перезапускает остальные.
- Новая generation не наследует старые correlation/request состояния.
- Quarantined Worker не попадает в автоматический recovery.
- Таймер использует монотонный Instant, а не системные часы.

## Ограничения

- 10 секунд — начальное внутреннее значение, пока не вынесено в конфигурацию Driver/Worker.
- Heartbeat lease для зависания после READY — следующий этап DEV336.
- Пока не реализован реальный C Worker launch через DriverManager; Python NativeDriverWorker остаётся текущим владельцем процессов.
- Это не тест аппаратного BACnet/Modbus/MQTT оборудования.
- Supervisor daemon / Windows Service / systemd ещё не реализованы.
- Локальный cargo запуск не выполнялся; результат проверок Linux/Windows и AVIC Core CI будет зафиксирован после GitHub Actions.

## Проверки DEV335

Ожидаемые CI: rustfmt, Rust tests, Clippy на Linux и Windows; полный AVIC Core CI.


## Дополнительная регрессия Modbus READY

В AVIC Core CI обнаружен устаревший ожидаемый идентификатор в native C Modbus READY тесте: тест ожидал `modbus`, тогда как negotiated catalog ID TCP-драйвера — `modbus-tcp` (RTU использует `modbus-rtu`). Тест исправлен на конкретный catalog ID; поведение Worker не менялось. Требуется повторный прогон упавших C libmodbus jobs.
