# DEV345 — самостоятельный Rust Runtime Host и управление Worker lifecycle

Дата: 30.11.2026  
Статус: implementation in progress; требуется Windows/Linux CI и end-to-end acceptance.

## Назначение

DEV345 добавляет отдельный процесс avic-runtime-host, который может запускаться независимо от Python Core. Host единолично создаёт WorkerSupervisor в owner thread, удерживает durable state lock/epoch, принимает аутентифицированный Host Control IPC и управляет жизненным циклом только тех Workers, которые присутствуют в локальном доверенном реестре.

Supervisor остаётся исключительно process/lifecycle Control Plane. Он не становится Command Engine, не арбитрирует физические команды и не становится маршрутизатором высокочастотных Point/Signal данных между Worker и Station Runtime. Любая команда к оборудованию должна пройти через единственный Rust Station Runtime Command Ownership (OWN) по ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md, включая Authority/Lease, Priority Arbitration/Fencing, Generation/Quality/Interlock Validation, bounded queue, Worker dispatch и отдельную Readback Verification. Host Control Start/Stop управляет только процессами и не выдаёт разрешение на управление оборудованием.

## Реализовано в этой ветке

- Cargo executable avic-runtime-host для Linux и Windows.
- CLI с обязательными абсолютными путями state/config/runtime и pinned SHA-256 реестра.
- Linux UDS listener с SO_PEERCRED; каталог runtime доступен Host и одной разрешённой Core group, socket mode 0660, directory mode 0710. UID/GID клиента проверяются до чтения запроса.
- Windows Named Pipe listener с локальным именем, DACL и проверкой client TokenUser SID.
- Host Control API v1 остаётся read-only и совместимым.
- Host Control API v2 добавляет start_worker / stop_worker. В запросе разрешён только зарегистрированный worker_id; executable, args, digest, scope и конфигурацию нельзя передать через IPC.
- Trusted Worker Registry загружается один раз при старте, проверяется по SHA-256, строгой JSON-схеме, защищённым Unix permissions, путям внутри worker_root, executable digest и runtime profile.
- Runtime profiles: native_c и python_xknx. Python XKNX запускается через закреплённый venv interpreter с -I -m module, а не притворяется C Worker.
- Worker startup staged: initialize (Supervisor READY v1: handshake_version + catalog driver_id) → configure → start; ответы коррелируются, READY payload сверяется с trusted WorkerIdentity/capabilities, затем проверяется RUNNING. Production registry Workers не могут downgrade до legacy initialized. Legacy initialized оставлен только для unregistered compatibility/test Workers. Startup deadline контролируется Supervisor watchdog.
- Watchdog выполняется в единственном Supervisor owner thread с периодом до 100 ms при idle.
- Критические watchdog events дописываются в watchdog-events.jsonl с sync_data. Ошибка сериализации/записи/sync_data не игнорируется: dispatcher выставляет fail-closed shutdown signal и завершает owner loop; Host останавливает IPC listener и возвращает ошибку процесса для restart policy service manager. Это намеренный fail-closed выбор, а не продолжение recovery при недостоверном audit journal. Физическое завершение дочерних Workers и OS-level restart policy должны подтверждаться отдельными fault-injection acceptance tests.
- SIGTERM/SIGINT на Linux и console control events на Windows запускают штатное завершение Host; Supervisor останавливает принадлежащие ему process trees.

## Конфигурация Worker Registry

Реестр — локальный JSON файл. Его SHA-256 передаётся Host из защищённой конфигурации service manager. Файл должен быть regular file, без symlink; в Linux владелец — Host account, mode 0600, родительский каталог Host-owned mode 0700. `worker_root` должен быть Host-owned и не иметь write bits (mode, например, 0500); Worker executable должен быть Host-owned, иметь execute bit и не иметь write bits. Это не позволяет запущенному Worker под той же service identity подменить собственный или соседний executable после проверки digest. Обновление пакетов выполняет отдельный trusted installer/updater при остановленном Host; Core и Workers не получают права записи в package tree.

Пример структуры (значения только демонстрационные; executable digest должен соответствовать реальному бинарному файлу):

~~~json
{
  "contract": "avic.runtime.worker-registry",
  "version": 1,
  "worker_root": "workers",
  "workers": [
    {
      "id": "driver-instance-uuid",
      "runtime_profile": "native_c",
      "executable": "modbus/avic-modbus-worker",
      "executable_sha256": "<64-hex-sha256>",
      "args": [],
      "scope": {
        "installation_id": "installation-id",
        "project_id": "project-id",
        "station_id": "station-id",
        "driver_instance_id": "driver-instance-uuid",
        "worker_id": "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5"
      },
      "identity": {
        "driver_id": "modbus-tcp",
        "package_version": "1.0.0",
        "package_sha256": "<64-hex-package-sha256>",
        "ipc_contract_version": "1.0",
        "capabilities": ["point.read"]
      },
      "worker_config": {
        "protocol": "modbus-tcp",
        "host": "192.0.2.10",
        "port": 502,
        "unit_id": 1,
        "bindings": []
      },
      "autostart": true,
      "critical": false,
      "restart": {
        "max_restarts": 3,
        "initial_backoff_ms": 250,
        "maximum_backoff_ms": 10000
      }
    }
  ]
}
~~~

autostart определяет, запускается ли Worker самим Host при старте/восстановлении Host. critical=true означает, что отказ запуска этого Worker блокирует готовность Host; critical разрешён только при autostart=true. Состояние autostart задаётся доверенным registry, а не угадывается по устаревшей записи Core.\n\nworker_config должен быть объектом не более 256 KiB и не должен содержать пароли, токены, private keys, credential-like поля или иные секреты. Аналогичные значения запрещены и в args. SecretStore reference handoff пока не реализован; до его появления реестр не принимает ни сами секреты, ни ссылки на них. Не помещать секреты в registry, args или worker_config даже в виде placeholder.

worker_root и executable — относительные пути без ..; канонический executable обязан оставаться внутри worker_root. На Linux registry loader дополнительно проверяет Host ownership и отсутствие write bits у каталога пакетов и executable; тесты отклоняют writable package paths. SHA-256 проверяется непосредственно перед запуском. Процесс создаётся без shell, с очищенным allowlist environment и OS process containment (Unix process group / Windows Job Object).

## Host Control

- API v1: ping, list_workers, worker_status.
- API v2: те же read-only операции плюс start_worker и stop_worker.
- start_worker принимает только объект с worker_id, ищет точную запись в startup registry и запускает её. Повторный запуск зарегистрированного уже активного ID отклоняется без создания второго процесса.
- Успешный Start означает, что запрос принят и Worker запущен/находится в startup lifecycle; это не подтверждение доступности физического устройства. Фактический статус следует читать через worker_status.
- Stop завершает только указанный Worker process tree.
- Python Linux UDS и Windows Named Pipe clients получили v2 методы start_worker / stop_worker; интеграция с DriverManager и Core reconnect/reconciliation ещё не выполнены.

## Runtime profiles

native_c запускает нативный C executable. python_xknx требует конкретный Python interpreter и isolated module launch (-I -m ...). Оба профиля получают process isolation и lifecycle ownership от Supervisor, но не смешивают зависимости, event loop или interpreter runtime.

## Архитектурная сверка с утверждённой архитектурой 30.11.2026\n\n| Архитектурный компонент | Граница ответственности DEV345 | Статус в текущем коде |\n|---|---|---|\n| Rust Command Engine / OWN | Не реализуется и не заменяется Host Control; все физические команды остаются только через OWN | В DEV345 нет реализации OWN и нет права Host управлять outputs |\n| Rust Station Runtime | Единственный production FBD Runtime и владелец Point/Signal + Worker Data/Command Plane | Не реализован в этом PR; это обязательная зависимость до подключения реальных C Workers |\n| Rust Supervisor / Runtime Host | OS process lifecycle, trusted registry, startup, watchdog, stop/restart/quarantine | Частично реализован; OS/service acceptance остаётся |\n| Native C Workers | Изолированный протокольный I/O; не самостоятельные владельцы выходов | Реестр и lifecycle bootstrap есть; production cutover не выполнен |\n| Python Core / Engineering Plane | Инженерный inventory/configuration и desired-state orchestration; не production FBD/control loop | Reconciliation с Host пока отсутствует |\n| Point/Signal Runtime | Канонические значения, quality, generation/sequence, snapshots/readback | Rust data plane и канонический Worker contract пока отсутствуют |\n| Deployment / Release Coordinator | Единый Release/Artifact/Generation и Stage → Validate → Commit → Recover | Не является частью DEV345; не подменять запуск Worker публикацией артефакта |\n\n**Жёсткие запреты:** Host Control не принимает произвольные executable/args/config; Supervisor не исполняет FBD, не принимает физические команды и не владеет Point/Signal; нельзя иметь двух process owners для одного Worker или двух output owners для одной точки; ACK не равен Readback; старое поколение не может управлять после fencing; восстановление не должно слепо повторять физические команды.\n\n## Разделение владельцев

| Компонент | Ответственность |
|---|---|
| Rust Runtime Host / Supervisor | OS process ownership, startup handshake, heartbeat, watchdog, fencing, restart/quarantine, Host Control |
| Python Core / DriverManager | DriverInstance inventory, лицензия, инженерная конфигурация, desired state и вызов Host Control |
| Rust Station Runtime | В перспективе — единственный владелец Point/Signal, FBD и прямого Worker Data/Command Plane |
| C Workers | Протокольный ввод/вывод |
| Python/XKNX Worker | Только KNX exception с отдельным Python runtime profile |

Host Control IPC не используется как hot data path. Прямой Worker ↔ Station Runtime data/command plane и канонический Point/Signal contract пока не реализованы.

### Жёсткий gate перед передачей существующих C Workers

В текущем коде Rust crate avic-system-runtime реализует Supervisor/process lifecycle, но отдельного production Rust Station Runtime с Point/Signal ownership, FBD execution и Worker Data/Command endpoint в репозитории пока нет. Текущий путь DriverManager → NativeWorkerPointAdapter / BacnetCWorkerPointAdapter / MqttCWorkerPointAdapter → NativeDriverWorker по-прежнему принадлежит Python Core и публикует данные в существующий Python PointRuntime.

Поэтому этот DEV345 PR нельзя трактовать как завершённую передачу производственных C Workers. Нельзя просто переключить DriverManager на start_worker: у Rust Host пока нет прямого потребителя их телеметрии и канала команд Station Runtime. Нельзя также возвращать телеметрию через Host Control или превращать Supervisor в proxy — это нарушит принятый ADR.

Следующий обязательный этап перед включением Host для реальных DriverInstance:
1. Реализовать отдельный Rust Station Runtime process/service и контракт Worker Data/Command IPC.
2. Разделить процессный control channel Supervisor ↔ Worker и прямой data/command channel Worker ↔ Station Runtime; Supervisor не читает/не пересылает значения.
3. Реализовать canonical Point/Signal contract, generation/sequence/quality validation и обратные команды через единый OWN.
4. Добавить C Worker acceptance tests с реальным Modbus/BACnet/MQTT бинарным процессом, направленным непосредственно в Rust Station Runtime.
5. Только после этого выполнять эксклюзивную DriverManager migration и удалять Python NativeDriverWorker recovery. До этого не допускается одновременное владение одним процессом.

Текущий Worker Registry является service-pinned bootstrap allowlist с экземплярами, а не окончательным динамическим каталогом драйверных пакетов. Для промышленного инженерного workflow следующим этапом нужно выделить доверенный подписанный Driver Catalog (executable/runtime profile/digest/capabilities/schema) и динамические WorkerInstance records (scope/config/revision/generation) без возможности передавать executable path из Core. Конфигурация экземпляра не должна содержать секреты; credential handoff выполняется через SecretStore.

## Эксплуатация и ограничения

- Linux: executable рассчитан на foreground service manager (systemd). Host и Core должны иметь согласованные service UID/GID; Host account должен иметь право назначить runtime directory/socket группе Core. Каталог socket: mode 0710, socket: 0660, peer identity дополнительно проверяется через SO_PEERCRED.
- Windows: executable имеет native SCM service entrypoint (service name AVICRuntimeHost), принимает STOP/SHUTDOWN и выполняет штатный shutdown. Для отладки доступен --console. Listener использует Named Pipe DACL и проверяет TokenUser SID. Installer, provisioning service account/SIDs/ACL и Python Windows client пока не реализованы.
- Реестр должен быть защищён ОС; digest pin должен находиться в защищённой конфигурации service manager. Подпись пакета/manifest и ротация ключей остаются отдельным security этапом.
- Core restart reconciliation, desired/observed state, reattach, BACnet per-device Worker mapping и migration C Worker ownership из Python adapters ещё не выполнены.
- Существующие Python NativeDriverWorker/adapter process ownership нельзя считать удалённым. Нельзя включать новый Host backend для активных C adapters до отдельной migration и parity acceptance.
- Watchdog event journal имеет append-only JSONL; rotation/retention и tamper-evident audit chain пока не реализованы.
- Supervisor process shutdown останавливает принадлежащие Workers; независимое переживание Host process crash и restart policy service manager проверяются отдельными fault-injection tests.

## Acceptance checklist\n\n- [x] До изменения сверены действующие ADR: `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md` и `docs/architecture/ARCHITECTURE_CHANGE_GATE_RU.md`.\n- [x] Host Control отделён от Command Ownership, Station Data Plane и Deployment Release Coordinator.\n- [x] После изменения фактический diff повторно сверён с архитектурой.\n- [ ] Core ↔ Host Desired/Observed State reconciliation, generation-aware restart/reconnect.\n- [ ] Rust Station Runtime + canonical Point/Signal + Worker Data/Command contract + single OWN path.

- [ ] Rust formatting, tests, Clippy на актуальном commit.
- [ ] Core Python CI на актуальном commit.
- [ ] Linux Host запускается независимо от Core; UDS auth и socket permissions проверены для разных service UIDs.
- [ ] Windows Host listener, DACL и SID auth проходят CI.
- [ ] Registry rejects wrong digest, path traversal, executable digest mismatch, unknown fields, secret keys and invalid Python profile.
- [ ] v1 read-only compatibility; v2 Start/Stop only by trusted ID.
- [ ] Startup initialize/configure/start response correlation and deadline tests.
- [ ] Duplicate start, stop, process exit, startup hang, heartbeat timeout, Core disconnect/reconnect, Host restart and orphan-process tests.
- [ ] Реальные Modbus/BACnet/MQTT C Worker binary parity tests.
- [ ] Python DriverManager migration and removal of adapter-owned recovery.
- [ ] Windows SCM registration/installer and Linux systemd install/upgrade acceptance.

**Статус готовности:** Host executable/control foundation implementation in progress. Не считать Runtime Host production-ready и не считать C Worker ownership migration завершённой до выполнения acceptance checklist.
