# DEV410 — bootstrap Host-owned DriverInstance store

Дата: 2026-12-02  
Статус: IMPLEMENTED FOUNDATION / DYNAMIC REGISTRATION NOT YET ENABLED

## Изменение

- Production `HostControlRuntime` открывает `driver-instance-generations.jsonl` через `HostGenerationLedger::open` до сигнала Host readiness.
- Инициализация ledger выполняется внутри единственного owner thread, после создания Supervisor и до автозапуска Worker-ов.
- Ошибка открытия, блокировки или восстановления ledger прерывает инициализацию Host fail-closed; Host не сообщает readiness.
- `HostInstanceTable` создаётся в том же owner thread и удерживается на протяжении dispatcher lifetime.
- Временный in-process/test режим `HostControlRuntime::start` остаётся без durable ledger.
- Добавлен regression test `production_host_opens_driver_instance_ledger_before_ready`, проверяющий наличие ledger до возврата из `start_production`.

## Архитектурная граница

Это первый lifecycle integration slice, не полноценная динамическая регистрация. Таблица и ledger пока не принимают Host Control register/start/stop/unregister requests. Host Control v3 не добавлен. Prepared instance ещё не запускается через таблицу. SerialLease не включён в instance record и не удерживается через STARTING/RUNNING/STOPPING/QUARANTINED. Никакой процессный lifecycle или serial-port ownership этим изменением не заявляется.

## Проверки и ограничения

- Изменён только Rust Runtime Host bootstrap и его regression test.
- На момент записи exact-HEAD CI не подтверждён; локальный `cargo test` не запускался. Никакие тесты не объявляются пройденными.
- Следующие блокеры: интегрировать register-only Host Control operation с durable table/ledger; затем start/stop с проверяемым Supervisor outcome; отдельно встроить SerialLease acquisition до spawn и передачу владения в quarantine до подтверждённого reap.
- Windows/Linux CI и fault-injection обязательны. PR #124 остаётся Draft.

## Изменённый файл

`rust/avic-system-runtime/src/host_control_runtime.rs`
