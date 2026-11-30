# Build/Test Log — DEV345 Runtime Host

Дата: 30.11.2026  
Ветка: runtime/standalone-host-worker-ownership-dev345  
Статус: implementation in progress; актуальный HEAD `563aa1ac`, CI запускается.

## Изменения

- Добавлен отдельный Rust executable avic-runtime-host.
- Добавлен защищённый Worker Registry с SHA-256 pin, strict schema, path confinement, executable hash check, runtime profiles и secret-field rejection.
- Host Control API v2: StartWorker/StopWorker только по ID из доверенного реестра; v1 read-only сохранён.
- Добавлен staged Worker startup: initialize с обязательным Supervisor READY v1 для trusted registry entries → configure → start; сверка driver identity и capabilities, handshake correlation, RUNNING confirmation и watchdog deadline. Legacy initialized не допускается для production registry entries.
- Host запускает Supervisor в отдельном owner thread с durable state directory/epoch.
- Watchdog events записываются в JSONL journal через единый helper с write_all + sync_data; события при startup critical Workers также журналируются. Ошибка записи/синхронизации при startup выставляет fail-closed signal и отменяет готовность Host; в рабочем цикле приводит к остановке Supervisor owner и принадлежащих ему Workers.
- Добавлены Unix failure-injection tests: запись watchdog journal на `/dev/full` ожидает ENOSPC; dispatcher-level test проверяет fail-closed signal и невозможность принять новые команды после отказа журнала. Существующий тест защиты от symlink сохранён. Dispatcher test подтверждает остановку owner loop, но не заменяет отдельный OS-level acceptance listener/exit-code и реальное завершение дочерних C Workers.
- Linux UDS permission model расширена для отдельной Core group: directory 0710, socket 0660 плюс SO_PEERCRED.
- Python Linux UDS и Windows Named Pipe clients получили v2 lifecycle methods и unit tests; Windows overlapped I/O требует CI на Windows.
- Linux SIGTERM/SIGINT and native Windows SCM STOP/SHUTDOWN handling; Windows console mode remains available via --console.
- Trusted autostart/critical policy allows Host to restore configured Workers after Host/service restart.

## Проверки

- Rust Supervisor CI на HEAD `8c72388d` (run #302): Linux и Windows formatting, Rust tests и Clippy — success.
- После добавления dispatcher-level failure-injection test Windows CI на `f6d95834` выявил только rustfmt-различие в расположении `where`; форматирование исправлено в `563aa1ac`, новый HEAD требует полного CI.
- Core CI на предыдущих HEAD был pending/cancelled; проверка нового HEAD `563aa1ac` ожидается.
- Dispatcher regression test на `/dev/full` проверяет: watchdog journal write failure → fail-closed atomic signal → dispatcher завершает owner loop → новые команды получают ServiceStopped.
- Проверка полного OS-level пути (IPC listener exit, process non-zero exit/restart policy) и остановки реального дочернего Worker отдельным acceptance ещё не выполнена.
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


## Архитектурная повторная сверка — 30.11.2026

После дополнительной сверки с утверждённой сегодня архитектурой обновлён документ `docs/architecture/RUNTIME_HOST_STANDALONE_WORKER_OWNERSHIP_DEV345_RU.md`.

Зафиксированы обязательные границы:
- Rust Supervisor — только OS process/lifecycle Control Plane; он не Command Engine, не OWN, не FBD Runtime и не Point/Signal proxy.
- Любая физическая команда должна проходить через единственный Rust Station Runtime Command Ownership (OWN) с Authority/Lease, Priority Arbitration/Fencing, Generation/Quality/Interlock Validation, bounded queue и отдельной Readback Verification.
- Worker Data/Command Plane должен быть прямым каналом Worker ↔ Station Runtime и не смешиваться с Host Control.
- Deployment Release Coordinator и Stage → Validate → Commit → Recover не подменяются StartWorker/StopWorker.
- Не допускаются два владельца одного процесса, два владельца физического выхода, generation mismatch, ACK как подмена Readback и слепое повторение физических команд.

Исправлена документационная коллизия watchdog: ошибка durable journal не «не блокирует recovery», а вызывает fail-closed остановку Host; OS-level подтверждение завершения Worker и service restart остаётся отдельным acceptance.

PR #82 приведён к обязательной структуре Architecture Gate. Новые изменения документации: commit `c72f005a47cb6d3c8d3ab9bd038b039ea1378f2e`.

## Проверки после архитектурной правки

- Rust Supervisor CI run #307 прошёл на предыдущем кодовом HEAD `2e6c2be862db3cab1a2ee91bc1b12df43784597d` (Linux + Windows).
- После документационного commit `c72f005a47cb6d3c8d3ab9bd038b039ea1378f2e` требуется новый Architecture Gate и Core CI; результаты ещё не получены.
- Документационная правка не меняет Rust executable/tests, но не объявляется прошедшей CI до фактического результата.
