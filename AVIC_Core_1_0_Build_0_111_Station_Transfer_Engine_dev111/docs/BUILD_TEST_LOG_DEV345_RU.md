# Build/Test Log — DEV345 Runtime Host

Дата: 30.11.2026  
Ветка: runtime/standalone-host-worker-ownership-dev345  
Статус: implementation in progress; CI для HEAD cb5a2a28 ожидается.

## Изменения

- Добавлен отдельный Rust executable avic-runtime-host.
- Добавлен защищённый Worker Registry с SHA-256 pin, strict schema, path confinement, executable hash check, runtime profiles и secret-field rejection.
- Host Control API v2: StartWorker/StopWorker только по ID из доверенного реестра; v1 read-only сохранён.
- Добавлен staged Worker startup: initialize с обязательным Supervisor READY v1 для trusted registry entries → configure → start; сверка driver identity и capabilities, handshake correlation, RUNNING confirmation и watchdog deadline. Legacy initialized не допускается для production registry entries.
- Host запускает Supervisor в отдельном owner thread с durable state directory/epoch.
- Watchdog events записываются в JSONL journal через единый helper с write_all + sync_data; события при startup critical Workers также журналируются. Ошибка записи/синхронизации при startup выставляет fail-closed signal и отменяет готовность Host; в рабочем цикле приводит к остановке Supervisor owner и принадлежащих ему Workers.
- Добавлен Unix regression test записи watchdog journal на `/dev/full`, ожидающий ENOSPC; существующий тест защиты от symlink остаётся.
- Linux UDS permission model расширена для отдельной Core group: directory 0710, socket 0660 плюс SO_PEERCRED.
- Python Linux UDS и Windows Named Pipe clients получили v2 lifecycle methods и unit tests; Windows overlapped I/O требует CI на Windows.
- Linux SIGTERM/SIGINT and native Windows SCM STOP/SHUTDOWN handling; Windows console mode remains available via --console.
- Trusted autostart/critical policy allows Host to restore configured Workers after Host/service restart.

## Проверки

- Rust Supervisor CI на HEAD `050247a2`: Linux и Windows formatting, tests и Clippy — success. Это подтверждает предыдущий HEAD, не текущие изменения журнала.
- Rust Supervisor CI на HEAD `7b6869a7` запущен, но после исправления newline encoding появился новый HEAD `cb5a2a28`; актуальная проверка для него ожидается.
- Core CI на HEAD `cb5a2a28`: ожидается.
- Локальная сборка Windows/Linux в этой сессии не заявляется.
- End-to-end тесты с реальными C Worker binaries пока не заявляются.

## Известные ограничения

- Native Windows SCM service entrypoint/installer и ACL provisioning не реализованы.
- Python Windows Named Pipe client добавлен, но ещё не подтверждён Windows CI и не подключён к DriverManager.
- DriverManager пока не переключён на Host Control lifecycle; существующие Python adapters всё ещё содержат process ownership/recovery.
- Core reconnect/reconciliation и BACnet per-device Worker registry generation mapping не завершены.
- Direct Worker ↔ Rust Station Runtime data/command plane не реализован и не заменяется Host Control proxy.
- Trusted production Worker startup требует strict READY v1: initialize payload включает handshake_version=1 и driver_id из trusted registry; Worker должен вернуть READY с точным driver_id/package_version/ipc_contract_version/capabilities. Legacy initialized допускается только для unregistered compatibility/test Workers. Реальные Modbus/BACnet/MQTT C binaries должны пройти Host-driven READY + heartbeat + configure/start parity acceptance.
- Registry signature/key rotation, secret handoff и journal rotation/tamper-evidence остаются отдельными этапами.

## Готовность

**Статус:** Host executable/control foundation — implementation in progress.  
**Не готово:** production service acceptance и передача process ownership всех C adapters.
