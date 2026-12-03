# Python runtime retirement and rebuild boundary (RU)

Дата: 2026-12-03
Статус: MIGRATION IN PROGRESS — не считать Python runtime выведенным из эксплуатации полностью.

## Целевая граница

Python AVIC Core сохраняется как инженерный/control-plane слой: проекты, конфигурация,
компиляция, инженерный UI/API, управление пользователями, лицензирование и подготовка
Station Artifacts.

Python не является владельцем:
- запуска, остановки, перезапуска или watchdog C Workers;
- владения COM/TTY/RS-485 портами и serial lease;
- BACnet/IP, BACnet MS/TP, Modbus TCP/RTU, MQTT или SNMP protocol I/O;
- Station Runtime ingress, point execution и FBD scheduling.

Целевой путь исполнения: C Worker → Rust Supervisor / Rust Station Runtime.
Supervisor — единственный владелец процессов и serial lease. Data plane идёт к
Station Runtime, не через Python и не через Supervisor hot-path.

## Удалено в DEV469

- Удалён весь закоммиченный generated package в build/lib/avic_core/ (177 файлов).
  Это устаревшая копия исходников, не канонический пакет и не место для исправлений.
- Добавлен .gitignore для build/dist, bytecode, pytest cache и egg-info, чтобы
  generated Python copies не возвращались в репозиторий.

## Что пока НЕ удалено

В исходном avic_core/drivers/ ещё присутствуют переходные компоненты:
- native_worker.py запускает дочерние процессы через Python subprocess.Popen;
- manager.py управляет lifecycle adapters и Python polling/event sessions;
- serial_port_lease.py содержит Python-владение serial lock;
- C Worker adapters используют Python launcher как транспортный IPC endpoint.

Это архитектурно устаревший слой и он НЕ должен считаться целевой production-реализацией.
Он пока оставлен, потому что в репозитории ещё нет завершённого Python↔Rust Host Control
client/API, который заменит эти вызовы без потери STOP/ACK, fencing, generation,
quarantine, serial-handle transfer и recovery semantics.

## Обязательный порядок вывода legacy

1. Реализовать и протестировать двунаправленный Host Control IPC client для Python
   engineering plane ↔ Rust Supervisor. Он отправляет намерения/конфигурацию, но не
   создаёт процессы и не открывает field transports.
2. Перевести DriverManager на Rust Host Control API; Rust Supervisor должен принимать
   start/stop/restart/deploy с Artifact ID + Generation и возвращать подтверждённое
   состояние.
3. Перенести serial lease и наследование FD/HANDLE целиком в Rust Supervisor.
4. Перевести adapters на получение telemetry/events через Runtime ingress; Python не
   должен быть hot-path транспорта или scheduler.
5. Добавить тесты запрета Python process spawn, serial open/lock, protocol socket I/O и
   fault-injection STOP/reap/restart/fencing.
6. Только после зелёного Windows/Linux CI удалить native_worker.py,
   serial_port_lease.py, legacy polling/event lifecycle и соответствующие тесты.
7. Затем собрать новый Python control plane по минимальному контракту и удалить
   неиспользуемые Python protocol engines/дубликаты после проверки импортов.

## Запреты

- Нельзя возвращать subprocess.Popen/asyncio.create_subprocess_* для C Workers в Python.
- Нельзя открывать COM/TTY из Python и нельзя владеть serial lease в Python.
- Нельзя добавлять Python protocol fallback для C Workers.
- Нельзя удалять канонические инженерные функции AVIC Core только потому, что они
  написаны на Python; они остаются вне field runtime.
- Generated build/ копии не являются исходниками и не должны коммититься.

## Приёмка

Статус "Python legacy runtime removed" разрешён только после выполнения всех пунктов
порядка вывода и подтверждения точного HEAD Windows/Linux CI. До этого статус —
"MIGRATION IN PROGRESS".
