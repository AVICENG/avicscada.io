# AVIC Supervisor — автономный Service Host

Дата: 29.11.2026

## Цель

Supervisor должен запускаться операционной системой после включения питания и восстанавливаться после аварийного завершения собственного процесса. Это отдельный уровень поверх per-Worker watchdog.

## DEV335

Добавлен исполняемый бинарник `avic-supervisor`:

- `--service --state-dir ABSOLUTE_PATH` — Windows Service Control Manager.
- `--console --state-dir ABSOLUTE_PATH` — foreground daemon для Linux/systemd.
- `--check --state-dir ABSOLUTE_PATH` — проверка durable epoch и эксклюзивного владения каталогом.
- `--help` — справка.
- Требуется абсолютный state directory; повторный запуск с тем же каталогом отклоняется durable lock.

После успешного открытия state directory бинарник создаёт `WorkerSupervisor::new_with_state_dir`, удерживает exclusive lock, вызывает watchdog tick каждые 100 мс, пишет события без IPC payload/секретов и при штатной остановке выполняет `stop_all`.

## Windows

- SCM service name: `AVICSupervisor`.
- Обрабатываются STOP и SHUTDOWN; остановка выполняется через atomic stop flag и graceful stop_all.
- PowerShell installer создаёт сервис с automatic start, virtual service account `NT SERVICE\AVICSupervisor`, отдельным ACL state directory и SCM failure actions 5/10/30 секунд.
- Windows Service Control Manager перезапускает упавший процесс и запускает его после reboot.

## Linux

Systemd unit:
- старт после network-online;
- отдельный системный пользователь `avic`;
- StateDirectory с mode 0700 и umask 0077;
- `Restart=on-failure`, StartLimit и graceful SIGTERM;
- ProtectSystem=strict, ProtectHome, PrivateTmp, NoNewPrivileges;
- доступ на запись ограничен state directory.

До установки пакета администратор должен создать пользователя `avic`, установить бинарник в `/usr/bin/avic-supervisor`, затем установить unit в `/etc/systemd/system/avic-supervisor.service`, выполнить daemon-reload и enable --now.

## Безопасность и границы

- Durable epoch lock предотвращает запуск второго Supervisor на том же локальном state directory.
- Не использовать сетевой/NFS state directory для file lock.
- Windows state directory ACL настраивает installer; при ручной установке ACL нужно задать отдельно.
- Log file находится в state directory; Unix permissions 0600, Windows наследует защищённый ACL каталога.
- Никакого TCP listener или открытого control endpoint в DEV335 нет.
- Service Host пока не принимает команды запуска Worker от Python Core: Control API и DriverManager client — следующие этапы.
- Пока нет Control API, сервис обеспечивает собственное автозапуск/перезапуск и независимый watchdog loop, но не запускает C Worker из конфигурации станции.

## Проверки перед production

- SCM install/start/stop/reboot/recovery actions на Windows Server и Windows 11.
- systemd enable/start/stop/reboot/restart-limit на Ubuntu LTS.
- Два параллельных экземпляра с одним state dir: второй обязан завершиться.
- аварийное завершение службы при активном Worker; process tree не должен оставаться orphan.
- проверка state directory ACL и log permissions.
- disk-full и повреждённый epoch log fault injection.
