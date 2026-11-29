# AVIC Core — журнал DEV308: lifecycle policy, identity и generation foundation

Дата: 29.11.2026  
Ветка: `runtime/rust-supervisor-dev295`  
Статус: первый изолированный слой policy primitives добавлен; runtime integration и CI acceptance не выполнены. Не считать DEV308 готовым.

## Цель этапа

Начать переход от DEV307 process MVP к Supervisor, который различает запуск процесса и готовность Worker, проверяет идентичность исполняемой версии и отклоняет сообщения от старых поколений. Сохранить разделение: Python Driver Manager управляет пакетами и транзакциями, Rust Supervisor — процессами/IPC, C Worker — протоколами; KNX остаётся согласованным Python-исключением.

## Изменения в коде

Добавлен модуль `rust/avic-system-runtime/src/lifecycle.rs` и экспортирован через `pub mod lifecycle`.

### Lifecycle policy

- Введены состояния: REGISTERED, STARTING, READY, DEGRADED, UNRESPONSIVE, STOPPING, STOPPED, EXITED, BACKOFF, RECOVERING, FAILED_LOCKOUT, DISABLED, QUARANTINED.
- Добавлена чистая функция `transition_allowed(from, to)` с явным графом допустимых переходов.
- Граф не разрешает REGISTERED → READY и STARTING → STOPPED: пропустить startup/handshake нельзя.
- Предусмотрены отдельные ветки деградации, потери heartbeat, восстановления, backoff, lockout и disable.

### Worker identity

Добавлен неизменяемый `WorkerIdentity`:
- worker_id;
- driver_id;
- package_version;
- package_sha256;
- executable_sha256;
- ipc_contract_version;
- полный набор capabilities.

Проверка:
- обязательные строковые поля не пусты;
- оба digest имеют строгий формат SHA-256 (64 hex символа);
- capabilities не содержат пустых значений;
- handshake identity сравнивает все поля и полный набор capabilities; частичное совпадение не принимается.

### Generation foundation

- Добавлен `WorkerGeneration`, начиная с generation 1.
- Следующее поколение только монотонно увеличивается.
- Переполнение u64 возвращает отказ, а не wrap-around.
- `accepts()` принимает только точное совпадение активной generation, поэтому позднее сообщение старого процесса может быть отвергнуто.

## Тесты, добавленные в исходный код

1. Lifecycle happy path и recovery.
2. Запрет пропуска STARTING/READY и запрещённых переходов.
3. Отказ от старой generation.
4. Отказ при переполнении generation.
5. Успешная сверка полной identity/capabilities и отказ при несовпадении package version/capabilities.
6. Отказ от malformed SHA-256 и пустого capability.

**Фактический статус тестов:** тесты написаны, но пока не запускались ни локально, ни в GitHub Actions. Не заявлять, что они прошли.

## Границы реализации — что ещё НЕ сделано

- Текущий `WorkerSupervisor::start()` всё ещё использует прежний WorkerState и сообщает Running после spawn.
- Новый lifecycle graph пока не подключён к ManagedWorker/WorkerSupervisor.
- READY handshake через stdin/stdout IPC ещё не реализован; новый WorkerIdentity пока не сериализуется и не обменивается с C Worker.
- Launch descriptor и повторная проверка executable digest перед spawn не реализованы.
- Реальный generation ещё не назначается child process и не включён в IPC envelope.
- Нет runtime rejection late frames/messages по generation.
- Нет аутентифицированного Python Core ↔ Rust control endpoint.
- Нет heartbeat/progress watchdog и полноценного restart circuit breaker.
- Нет Windows Job Objects / Linux process-group+cgroup containment.
- Нет safe replacement, candidate preflight, atomic routing switch и rollback orchestration.
- Нет performance baseline и hardware acceptance.

## CI / регрессия

После исправления cross-platform rustfmt создан CI run №1169 (commit `0c2b1c524155e4730298432b396d5c56e1da9ed5`). На момент начала DEV308 run оставался в pending и jobs ещё не были опубликованы. До проверки Windows и Linux `cargo fmt`, `cargo test --all-targets`, `cargo clippy --all-targets -- -D warnings`, Python regression и обязательных C jobs acceptance DEV307 не закрыта.

## Следующие шаги DEV308

1. Дождаться и разобрать CI DEV307; исправить все format/test/clippy ошибки.
2. Подключить state transitions к реальному ManagedWorker, не меняя READY на spawn success.
3. Реализовать bounded READY handshake с deadline и строгой сверкой WorkerIdentity.
4. Назначать generation до запуска и включить её в каждый IPC envelope; отклонять stale generation до передачи данных в Core.
5. Добавить тесты fake Worker: корректный handshake, неверная версия/хэш/capabilities, timeout, malformed frame, позднее сообщение предыдущей generation.
6. После этого переходить к OS process containment и safe replacement.

## Критерий завершения

DEV308 не считается завершённым, пока READY handshake и generation fencing не работают end-to-end на Linux и Windows, тесты не проходят на обеих платформах, а Python/C regression остаётся зелёной. Unit tests чистой policy-модели — только фундамент, не доказательство runtime readiness.


## Дополнение DEV309–DEV310 — 29.11.2026

### DEV309: исправление rustfmt по результату CI

CI run №1175 остановил Linux Rust job на `cargo fmt --check`. Причина — канонический перенос `match` в stdin writer и форматирование трёх выражений в `lifecycle.rs`; тесты и Clippy в этом run не запускались из-за последовательности шагов workflow.

Исправления внесены в:
- `rust/avic-system-runtime/src/lib.rs`;
- `rust/avic-system-runtime/src/lifecycle.rs`.

Новый CI run №1183 запущен для обновлённой ветки. На момент записи результата run ещё не завершён; DEV309 не принят до успешного Linux и Windows Rust matrix.

### DEV310: доступность состояния QUARANTINED

Проверка графа выявила важный пробел: состояние `QUARANTINED` было объявлено и имело выход только в `DISABLED`, но ни один переход не позволял реально войти в него. Это делало невозможным формальное отражение несовпадения identity/capabilities или другого нарушения доверия после запуска.

Добавлены явные переходы в `QUARANTINED` из STARTING, READY, DEGRADED, UNRESPONSIVE, RECOVERING и BACKOFF. Добавлен тест, проверяющий эти переходы и запрещающий выход из карантина напрямую в READY. Выход из карантина возможен только через DISABLED и отдельную последующую регистрацию.

**Ограничение:** это по-прежнему policy graph. Он ещё не подключён к ManagedWorker, реальному READY handshake или обработчику identity mismatch. Код тестов добавлен, но пока не считается прошедшим до CI.


## DEV311–DEV312 — подключение lifecycle policy к ManagedWorker, 29.11.2026

### DEV311: runtime теперь отражает lifecycle и generation

Ранее `lifecycle.rs` был отдельным policy-модулем. В DEV311 он подключён к фактическому `ManagedWorker`:
- после spawn Worker переходит REGISTERED → STARTING;
- успешный запуск процесса **не** переводит Worker в READY;
- обнаружение завершения процесса фиксирует EXITED;
- restart проходит через BACKOFF → STARTING;
- штатная остановка проходит через STOPPING → STOPPED;
- исчерпание restart budget фиксирует FAILED_LOCKOUT;
- публичные методы `lifecycle_state()` и `generation()` позволяют прочитать эти значения.

Generation увеличивается на каждом новом процессе и не допускает переполнения. Добавлены runtime-тесты для start/stop, restart, поколения 1 → 2 и lockout.

### DEV312: terminal lockout

Исправлены граничные сценарии:
- FAILED_LOCKOUT стабилен при повторном status/restart request;
- повторный restart не пытается незаконно перевести FAILED_LOCKOUT обратно в EXITED;
- generation exhaustion переводит Worker в FAILED_LOCKOUT;
- stop разрешён для EXITED, BACKOFF, FAILED_LOCKOUT и QUARANTINED.

**Ограничения:** READY handshake пока не реализован; lifecycle не подтверждает готовность протокольного стека. Generation пока не добавлен в IPC framing со стороны Supervisor, не используется для отбрасывания входящих stale frames и не связан с heartbeat/watchdog. Native process containment и verified executable digest остаются отдельными задачами.

**Тестовый статус:** тесты добавлены, но локально не запускались в этой среде. Требуется Linux + Windows CI: fmt, test, clippy и полная регрессия. DEV311–312 не считать принятыми до зелёного CI.


## DEV313 — cross-platform rustfmt correction, 29.11.2026

### Результат CI run 46258558365

- Linux и Windows Rust jobs остановились на `cargo fmt --check`; компиляция, unit tests и Clippy не запускались.
- Причина: импорт lifecycle был размещён ниже стандартных use; rustfmt перемещает его сразу после `pub mod lifecycle`. Также требовалось каноническое форматирование `transition_to()` и одного `assert_eq!`.
- Внесено исправление в `rust/avic-system-runtime/src/lib.rs`: порядок import и два форматных участка приведены к rustfmt 1.100.1.
- Остальные C jobs этого запуска прошли, включая Modbus Linux/Windows и ASan/UBSan/LSan; Python 3.11/3.12/3.13 jobs ещё выполнялись на момент сбора статуса.

### Статус

Исправление отправлено коммитом `ac943af3db0996095e34f32f466536b694f6c2d1`. Нужен новый Linux + Windows Rust run. Пока не заявляем, что rustfmt, cargo test или Clippy прошли; следующие реальные задачи — authenticated READY handshake, IPC generation fencing и OS process containment.
