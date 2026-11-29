# DEV335 — автономный Supervisor Service Host

Дата: 29.11.2026  
Ветка: `runtime/supervisor-service-host-dev335`  
Статус: бинарник, Windows SCM host, systemd unit и installer внесены; CI ожидается.

## Изменения

- Добавлен исполняемый `avic-supervisor` с режимами `--service`, `--console`, `--check`, `--help`.
- В production modes используется только `WorkerSupervisor::new_with_state_dir`; ephemeral `new()` не используется.
- Supervisor удерживает durable exclusive epoch lock в течение жизни службы.
- Автономный цикл вызывает `watchdog_tick()` каждые 100 мс независимо от Python Core.
- На остановке службы выполняется `stop_all`; ошибки остановки приводят к ненулевому service exit.
- Windows: SCM handler для STOP/SHUTDOWN, StartPending/Running/Stopped status, virtual service account и failure actions 5/10/30 секунд.
- Linux: systemd unit с restart-on-failure, ограниченным state directory, umask 0077 и graceful SIGTERM.
- Добавлен Windows PowerShell installer с ACL state directory.
- Добавлены CLI unit tests.
- Log file пишется в state directory; IPC payload и секреты в лог не выводятся.

## Collision review

- DEV335 ответвлён от DEV334; не меняет C Worker protocol, READY или heartbeat envelope.
- Windows service и Linux systemd используют один и тот же бинарник и durable epoch API.
- Сетевой Control API намеренно не добавлялся: это отдельный защищённый IPC этап.
- Python DriverManager пока не подключён к service host; процессами C Worker он ещё владеет самостоятельно.
- Не включать service host в клиентский production deployment до завершения Control API и единого владельца Worker.

## Проверки

- Rust Supervisor CI Linux/Windows ожидается; Windows job обязана собрать windows-service API.
- Полная AVIC Core CI ожидается.
- Установочные сценарии SCM/systemd требуют реальных VM/OS acceptance; локально в этой сессии не запускались.

## Ограничения

- Control API для Core ещё отсутствует.
- Нет регистрации/запуска Worker по запросу Core.
- Нет автоматического reinitialize/configure/start после Worker restart.
- Нет Windows Service install/uninstall round-trip на реальной машине.
- Нет systemd reboot acceptance на Linux VM.
- Windows ACL создаётся installer-ом; ручная установка должна повторить те же ACL.
- Log rotation ещё не добавлена; перед production нужен bounded log retention.

## Решение

DEV335 создаёт системный уровень автозапуска и перезапуска самого Supervisor после power loss/process crash. Он не объявляется полным Recovery Manager, пока Core Control API и восстановление Worker configuration не готовы.
