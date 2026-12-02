# DEV408 — Project-scoped Host Instance identity and durable Generation Ledger

Дата: 2026-12-02  
PR: #124 (Draft)

## Изменения

### 1. Полный scope ключа DriverInstance

Исправлен ключ Host Instance Table. Ранее он содержал installation_id + station_id + driver_instance_id и не учитывал project_id. Теперь ключ включает все четыре измерения:

- installation_id
- project_id
- station_id
- driver_instance_id

Публичные lookup/state-transition/unregister методы HostInstanceTable теперь требуют project_id. Это предотвращает коллизии одинакового driver_instance_id в разных проектах и исключает изменение состояния чужой записи.

Добавлен регрессионный тест `project_id_is_part_of_instance_identity_and_generation_scope`: две записи с одинаковыми installation/station/driver-instance и разными project_id существуют независимо; STOP-переход одной записи не изменяет другую.

### 2. Durable ledger использует тот же scope

`LedgerInstanceKey` в `host_generation_ledger.rs` также включает project_id. Поле записывается в каждый durable event и восстанавливается при replay. Это важно: если только in-memory table использует project_id, а durable high-water ledger нет, generation fencing остаётся уязвимым для межпроектной коллизии.

Добавлен тест `project_id_is_part_of_durable_generation_and_replay_scope`, который:
- регистрирует одинаковые generation/driver-instance в двух разных проектах;
- переводит только одну запись в STOPPED;
- закрывает и повторно открывает ledger;
- проверяет независимый high-water и recovery fencing обеих записей.

### 3. Версия формата

Из-за добавления обязательного project_id формат ledger повышен с v1 до v2. Старый v1 ledger без project scope теперь явно отвергается с `UnsupportedVersion`; автоматической миграции с догадкой о принадлежности старых записей проектам нет.

Добавлен отрицательный тест `rejects_legacy_unscoped_ledger_version_one`. Для будущей production миграции потребуется отдельная явная процедура сопоставления старых записей с проектами либо безопасное удаление/пересоздание ledger при подтверждённо пустом реестре экземпляров.

### 4. Architecture Gate

Gate теперь проверяет:
- project_id в ключе и durable event serialization/recovery;
- новые project isolation regression tests;
- ledger format v2 и fail-closed rejection старого v1 формата.

Исправлена лишняя indentation в Python heredoc перед DEV406 Host Instance Table checks.

## Что уже обеспечивает DEV407 ledger (не является новой функцией DEV408)

- append-only event journal с SHA-256 checksum;
- exclusive OS file lock;
- bounded file/record sizes;
- write + sync_all перед подтверждением mutation;
- poison-on-ambiguous-append-failure;
- monotonic sequence validation;
- fail-closed handling полного повреждённого record;
- recovery только неполного конечного tail;
- Prepared/Active записи предыдущего Host epoch восстанавливаются как Quarantined, а не как живые процессы.

## Открытые блокеры — не объявлять Dynamic Registration готовой

- HostGenerationLedger пока не интегрирован в Host Control owner-thread.
- HostInstanceTable пока остаётся in-memory и не выполняет transaction «durable ledger commit → table mutation».
- Нет durable request_id idempotency/replay ledger для Host Control команд.
- Нет dynamic register/start/stop/unregister Host Control operations.
- Нет atomic lifecycle transaction между durable intent, WorkerSupervisor::start/stop, process identity/reap и ledger state.
- Нет восстановления descriptor/config из доверенного project artifact store; ledger хранит digest/generation, но не восстанавливает WorkerSpec.
- Нет Rust-owned Serial Lease для Modbus RTU и BACnet MS/TP.
- Нет подтверждённого direct Worker Data Plane v1 для этих четырёх Workers.

## ## DEV408 — durable lifecycle helper и exact-HEAD validation

Дополнительно добавлены в HostInstanceTable методы:
- `register_durable`: сначала durable ledger register+sync, затем подготовка/внесение in-memory projection; при восстановлении descriptor повторно проходит trusted profile validation, а состояние берётся из ledger.
- `transition_durable`: допустимый переход проверяется, затем ledger commit+sync, затем обновляется in-memory state.
- `unregister_durable`: разрешён только STOPPED; tombstone остаётся в high-water ledger.
- Regression `durable_lifecycle_commits_before_table_transition_and_preserves_tombstone` проверяет ACTIVE → STOPPED → unregister, повторное открытие и сохранение generation tombstone.

Implementation code HEAD DEV408: `a7f782e269414855624dc3d4613e235f7a261ae5`. Subsequent commit in this log updates documentation only.

На этом HEAD запущены:
- Architecture Gate: queued;
- Rust Supervisor CI: Windows + Linux queued;
- AVIC Core CI: pending;
- BACnet/IP CI: Windows + Linux queued;
- BACnet MS/TP foundation CI: Windows + Linux queued;
- Worker Data Plane SDK CI: Linux + ASan/UBSan + Windows queued;
- SNMP и KNX CI: queued.

Ни один из этих статусов не засчитывается как PASS. Тесты локально в этой сессии не запускались; результат будет принят только из exact-HEAD Actions. Recovery regression explicitly expects a durably STOPPED project instance to remain STOPPED, while only a still-PREPARED instance in another project is fenced to QUARANTINED.

PR #124 остаётся Draft. Изменения исправляют project isolation и durable generation identity; они не включают dynamic process launch и не повышают готовность Modbus/BACnet Workers.
