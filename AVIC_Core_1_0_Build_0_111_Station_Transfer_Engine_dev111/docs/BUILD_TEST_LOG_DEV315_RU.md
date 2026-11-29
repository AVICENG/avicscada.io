# AVIC System Supervisor — DEV315 Process Host

Дата: 29.11.2026  
Ветка: `runtime/rust-supervisor-dev295`  
Этап: **S1 — Process Host (первый технический срез)**

## Что изменено

- Добавлен `process_host.rs`, отделяющий OS process containment от протокольной логики.
- `WorkerSpec` теперь требует ожидаемый SHA-256 исполняемого файла. До spawn Supervisor канонизирует путь, вычисляет SHA-256 потоком и отказывает при несовпадении.
- Unix Worker запускается в отдельной process group, назначенной до exec через `CommandExt::process_group(0)`. Остановка посылает SIGKILL всей группе, а не только PID лидера.
- Windows Worker назначается в Job Object с `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Закрытие последнего handle завершает оставшихся членов Job Object.
- При неожиданном выходе leader Supervisor закрывает containment boundary, чтобы завершить оставшихся потомков.
- Добавлены тесты SHA-256: matching digest, mismatch и malformed digest.
- Добавлен Linux integration test: Worker создаёт grandchild, затем проверяется прекращение всей process group.
- Добавлен Windows integration test: проверяется членство Worker в Job Object и завершение при закрытии последнего handle.

## Важные ограничения — S1 НЕ ЗАКРЫТ

1. Windows Job Object пока назначается сразу после `Command::spawn()`. До завершения отдельного suspended-start пути остаётся короткое окно между запуском процесса и назначением Job Object. Это не production-grade гарантия от мгновенного spawn потомка.
2. Linux process group защищает от обычных потомков, наследующих группу, но не является security sandbox: процесс с соответствующими полномочиями может создать новую session/group. Для строгого контроля требуется cgroup v2 или systemd scope.
3. SHA-256 проверяется непосредственно перед spawn, но исполняемый файл запускается по пути. Полная защита от TOCTOU требует immutable active package directory/ACL и последующего усиления механизма запуска.
4. Пока нет resource limits (CPU/memory/process count/handles), отдельной OS identity, полного bounded graceful stop и подтверждения всех reader/writer thread joins.
5. Windows и Linux integration acceptance ещё ожидают CI. Локальный cargo/rustc в текущей рабочей среде отсутствует; результаты не объявляются заранее.

## Проверки CI

Новый workflow должен проверить:
- `cargo fmt --check`;
- `cargo test --all-targets` на Linux и Windows;
- `cargo clippy --all-targets -- -D warnings`.

До получения зелёных Linux и Windows jobs S1 остаётся в статусе **IN PROGRESS**. Коммит среза: `38735eeaf873d3a461debf94450456278c5527ae`.

## Следующий шаг

- Проверить CI, исправить compile/test/Clippy ошибки.
- Устранить Windows suspended-start race и добавить проверку отсутствия orphan descendants на Windows.
- Усилить Linux containment до cgroup v2/systemd scope с безопасным fallback-поведением.
- Затем добавить resource limits и bounded stop/reap.


## DEV316 — владение I/O потоками и корректный stop order

- `ManagedWorker` сохраняет JoinHandle для stdin writer, stdout reader и stderr drainer.
- На stop/restart закрываются manager-owned IPC каналы, затем выполняется join всех трёх потоков.
- Ошибка `Child::wait()` больше не игнорируется и не превращается в ложный STOPPED.
- Исправлен Windows порядок: Job Object закрывается до ожидания Child, иначе KILL_ON_JOB_CLOSE не срабатывает до входа в wait.

Ограничение: join сейчас блокирующий без отдельного deadline. В следующем подэтапе добавляется bounded join; STOPPED нельзя фиксировать при незавершённом потоке. Проверка CI ещё не завершена.


## DEV317 — CI regression correction

- Исправлены два пропущенных `;` после `match` при создании stdout reader и stderr drainer. Из-за этого `cargo fmt --check` не мог разобрать `lib.rs`, и Linux/Windows Rust jobs останавливались до unit tests и Clippy.
- В ошибочном пути создания stderr drainer исправлен порядок завершения Windows Worker: Job Object закрывается до `child.wait()`, чтобы `KILL_ON_JOB_CLOSE` сработал до ожидания процесса.
- Исправление узкое и не меняет протокол IPC или lifecycle policy.
- Проверка: исходник и журнал обновлены одним коммитом; повторный CI обязателен. Локальный Rust toolchain в текущей среде отсутствует.


## DEV317.1 — rustfmt correction

- Первый повторный CI подтвердил, что синтаксические ошибки устранены, но cargo fmt --check обнаружил форматирующие расхождения в обоих Rust-файлах.
- Применено форматирование rustfmt к lifecycle error paths, process spawn chain, validation predicate, Windows Job Object setup и platform tests.
- Unit tests и Clippy в этом run не запускались, потому что workflow останавливается на formatting gate. Следующий CI должен пройти форматирование и перейти к реальной компиляции/тестам.


## DEV317.2 — выравнивание вложенных lifecycle chains

- Повторная ручная сверка rustfmt diff выявила, что цепочки terminate в stop/restart имели лишний отступ после пакетной правки; status path был отформатирован корректно.
- Исправлены оба вложенных блока с точным отступом rustfmt до повторного CI.


## DEV317.3 — исправления Rust CI по Windows/Linux

- Исправлены Windows API imports для Job Objects: CreateJobObjectW, AssignProcessToJobObject и IsProcessInJob используют Win32::System::JobObjects; добавлен feature Win32_Security.
- ProcessContainment теперь реализует Drop на всех платформах (Windows закрывает Job handle; Unix Drop пустой), поэтому явное освобождение containment не вызывает Clippy drop_non_drop и сохраняет требуемую семантику Windows.
- Удалено неиспользуемое хранение/чтение SHA-256 из VerifiedExecutable; digest по-прежнему проверяется до запуска, а canonical path остаётся результатом проверки.
- Предыдущий CI выявил эти compile/lint ошибки; исправление ожидает повторного Linux/Windows CI. Никакие warnings не подавлялись.

## DEV317.4 — точная коррекция rustfmt после повторного CI

- Повторный CI на DEV317.3 подтвердил, что Linux и Windows Rust jobs останавливаются на первом gate `cargo fmt --check`.
- По фактическому diff workflow исправлены лишняя пустая строка в `VerifiedExecutable::path` и порядок импорта `AssignProcessToJobObject` в Windows Job Object блоке.
- Это исключительно форматная коррекция; логика запуска и containment не менялась.
- Linux и Windows Python regression jobs продолжают выполняться независимо; Rust unit tests/Clippy пока не подтверждены, так как formatting gate завершился с ошибкой.
- Следующий CI обязателен. S1 остаётся **IN PROGRESS** до успешного fmt, test и Clippy на обеих платформах.

## DEV317.5 — исправлена семантика Windows Job Object acceptance test

- Linux Rust job на DEV317.4 прошёл: 18 тестов успешно, 2 child-fixture теста намеренно ignored; Clippy с `-D warnings` успешно.
- Windows fmt прошёл, компиляция прошла, но тест `windows_worker_is_assigned_to_kill_on_close_job_object` ошибочно требовал ненулевой exit code после закрытия Job Object.
- Документация Microsoft гарантирует завершение процессов при закрытии последнего handle с `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, но не задаёт для этого сценария конкретное значение exit code. Поэтому тест теперь проверяет, что Worker был жив до закрытия handle и завершился в пределах 5 секунд после закрытия; произвольное требование к коду возврата удалено.
- Проверка членства процесса в Job Object через `IsProcessInJob` сохранена.
- Это исправление теста, не ослабление политики containment. Повторный Windows/Linux CI обязателен; до его результата S1 остаётся IN PROGRESS.


## DEV318 — bounded join для Worker I/O threads

- Метод ManagedWorker::close_io_threads() теперь использует единый общий deadline 2 секунды на завершение трёх потоков: stdin writer, stdout reader и stderr drainer. Лимит общий, а не 2 секунды на каждый поток.
- Сначала освобождаются manager-owned outbound/inbound channels, затем потоки проверяются через JoinHandle::is_finished(). Join выполняется только после фактического завершения потока.
- При истечении deadline возвращается отдельная ошибка IoThreadJoinTimeout; незавершённый JoinHandle остаётся в ManagedWorker, поэтому последующая попытка stop может повторить ожидание и корректно собрать поток.
- При panic потока возвращается явная IPC-ошибка; Worker не помечается STOPPED, поскольку stop() выставляет stopped=true и переходит в STOPPED только после успешного закрытия всех потоков.
- Restart также не создаёт новое поколение, если закрытие старых потоков завершилось тайм-аутом.
- Добавлен регрессионный тест: искусственно заблокированный поток вызывает bounded timeout, handle сохраняется; после освобождения блокировки повторный join завершается успешно и handle удаляется.
- Локальный Rust toolchain в среде автора недоступен. Требуются GitHub Actions Linux + Windows: cargo fmt --check, cargo test --all-targets, cargo clippy --all-targets -- -D warnings.
- S1 остаётся IN PROGRESS: bounded join закрывает один риск, но не решает Windows suspended-start race, Linux cgroup containment, resource limits, executable TOCTOU и descendant-held pipe handles.


## DEV318.1 — rustfmt follow-up

- Rust CI run 46270778973 остановился на первом gate cargo fmt --check: выявлены только форматирование helper join_finished_thread и перенос длинного write! в Display.
- Исправлены оба rustfmt diff без изменения поведения.
- Компиляция, unit tests и Clippy на DEV318 ещё не подтверждены; следующий Linux/Windows CI обязателен.

## DEV318.2 — исправление вывода типа в регрессионном тесте bounded join

- Новый CI на DEV318.1 прошёл formatting gate, но компиляция Rust unit tests остановилась на E0282: компилятор не мог вывести тип канала release_tx/release_rx в тесте io_thread_join_timeout_retains_handle_for_retry.
- Указан явный тип сообщения канала `()`. Поведение теста не меняется: отправка данных не используется, закрытие sender освобождает receiver.
- Linux/Windows компиляция, полный набор тестов и Clippy должны быть повторно подтверждены новым CI. S1 остаётся IN PROGRESS.

## DEV319 — проектирование Windows creation-time Job assignment (перед реализацией)

- Подтверждено, что текущая последовательность `Command::spawn() → AssignProcessToJobObject()` оставляет окно запуска до containment.
- Выбрана целевая схема Windows 10+/Server 2016+: `CreateProcessW + STARTUPINFOEXW + PROC_THREAD_ATTRIBUTE_JOB_LIST + CREATE_SUSPENDED`, проверка `IsProcessInJob` до `ResumeThread`.
- Child stdio handles будут передаваться только через `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`; parent-side handles остаются non-inheritable. Нужен Windows-specific launcher и общий процессный abstraction вместо прямого использования `std::process::Child` в ManagedWorker.
- Небезопасный fallback на обычный spawn с последующим назначением Job запрещён; при недоступности creation-time assignment — fail-closed.
- Учтено ограничение публичного API contract: подтверждено назначение Job до исполнения первичного потока, но не заявляется полная транзакционная гарантия при аварии создателя посреди CreateProcessW.
- Это архитектурный план, не реализация. Код и Windows acceptance tests будут добавлены отдельным изменением после прохождения текущего CI DEV318.2.


## DEV318.3 — Rust gates зелёные; общая CI-матрица продолжается

- CI run #1231 (run ID 46273421734) на HEAD `220fc3120e00ea1b60f5d78f4f126d7d73919123`: оба Rust System Runtime jobs завершились **success** — Linux и Windows; пройдены cargo fmt, supervisor unit tests и Clippy.
- На момент записи завершены 24 из 27 jobs; ошибок нет. Оставались три Windows Python regression jobs (Python 3.11, 3.12, 3.13).
- Это подтверждает исправление DEV318.2 на обеих Rust платформах, но ещё не означает завершение полной CI матрицы.
- Следующий этап DEV319.1: Windows-specific process abstraction и запуск через suspended primary thread, Job Object assignment + handle allowlist до ResumeThread. До зелёного полного CI и повторной acceptance PR остаётся Draft.


## DEV320 — Linux cgroup v2 containment design (проектирование)

- Зафиксирована целевая строгая модель: отдельный leaf cgroup на generation; лимиты memory.max/cpu.max/pids.max до spawn; запуск непосредственно в cgroup через clone3(CLONE_INTO_CGROUP); завершение дерева через cgroup.kill; подтверждение populated=0 и reap до STOPPED.
- CLONE_INTO_CGROUP поддерживается с Linux 5.7, cgroup.kill — с Linux 5.14. Strict profile требует оба механизма и delegated cgroup v2; иначе fail-closed. Обычный process-group kill не является production fallback.
- Отдельно запрещено делегировать Worker право записи в cgroup.kill или родительский delegated subtree.
- Это архитектурный design, не кодовая реализация. После Windows DEV319.1 — отдельный Linux implementation/acceptance этап с clone3 fixture, setsid descendant и concurrent fork tests.


## DEV319.1 — Windows suspended-start launcher (первый интеграционный срез)

- ManagedWorker переведён с прямого владения std::process::Child на платформенный WorkerProcess; IPC writer/reader/drainer сохраняют прежние ограниченные очереди и framing.
- Windows создаёт Job Object до запуска, устанавливает KILL_ON_JOB_CLOSE, готовит три anonymous pipes; parent ends non-inheritable, PROC_THREAD_ATTRIBUTE_HANDLE_LIST разрешает наследование только child stdio handles.
- PROC_THREAD_ATTRIBUTE_JOB_LIST назначает Job при CreateProcessW; первичный поток создаётся CREATE_SUSPENDED. IsProcessInJob проверяется до ResumeThread. Небезопасного fallback на обычный spawn нет.
- Windows integration test проверяет suspended-start containment и завершение по закрытию Job. Linux process-group test переведён на WorkerProcess abstraction.
- windows-sys feature Win32_System_Pipes добавлен для CreatePipe.
- Ограничение: environment пока наследуется от Supervisor (lpEnvironment=NULL); минимальный allowlist environment и current-directory policy остаются следующими security-hardening задачами. Полная транзакционная гарантия на аварийное завершение creator посреди CreateProcessW не заявляется.
- Локальный Rust toolchain отсутствует. Обязательны GitHub Actions fmt/test/Clippy на Linux и Windows. S1 остаётся IN PROGRESS до зелёного CI и полного acceptance.


## DEV319.1.1 — process abstraction correction

- Исправлено поле ManagedWorker: прямой Child заменён на WorkerProcess (SpawnedWorkerIo уже использовал WorkerProcess).
- ResumeThread теперь требует предыдущий suspend count ровно 1; значение 0 или неожиданное значение приводит к TerminateProcess и отказу запуска, а не к предположению, что процесс оставался suspended.
- Следующий CI проверит rustfmt, Linux/Windows compile/tests и Clippy. До результата реализация не объявляется принятой.


## DEV319.1.2 — rustfmt и исправление Windows fixture path

- Rust CI run #1240 выявил только formatting gate на первом срезе DEV319.1; процессная логика ещё не компилировалась и не тестировалась.
- process_host.rs приведён к rustfmt style до повторного CI.
- Исправлен Windows fixture executable path: предыдущая JS-экранировка превратила обратные слеши и последовательность \\v в управляющий символ; теперь используется корректный Rust raw string.
- Windows/Linux compile, tests и Clippy ожидают повторной проверки. Код не считается принятым до полного CI.


## DEV319.1.3 — изоляция окружения Worker

- Сверка с действующим Python NativeDriverWorker показала, что он передавал C Worker только allowlist PATH/SYSTEMROOT/WINDIR/TEMP/TMP/TMPDIR/LANG/LC_ALL. Первый Rust launcher не должен расширять этот доступ до полного окружения Supervisor.
- Unix launch теперь выполняет env_clear() и передаёт только те allowlist переменные, которые реально существуют.
- Windows launch строит отсортированный UTF-16 environment block, передаёт CREATE_UNICODE_ENVIRONMENT и тот же allowlist; секреты и произвольные переменные Core не наследуются.
- Добавлен regression test, проверяющий исключение произвольной переменной AVIC_SUPERVISOR_TEST_SECRET из Worker environment.
- Текущий CI DEV319.1 должен повторно подтвердить fmt/compile/tests/Clippy на обеих платформах.


### DEV319.1.4 — Windows command-line quoting regression

- Добавлены Windows-only тесты построения command line для обычного аргумента, пути с пробелами, пустой строки, встроенной кавычки и завершающего обратного слеша.
- Цель: не допустить порчи argv при CreateProcessW и сохранить корректную передачу абсолютного пути и параметров Worker.
- Проверка будет выполнена в следующем Windows Rust CI; локальный Rust toolchain в текущем окружении отсутствует.


### DEV319.1.5 — Rust allowlist compile correction

- В safe_environment исправлено разыменование ключей из статического allowlist при вызове var_os и создании OsString.
- Это устраняет неоднозначность типов для Windows/Linux компилятора без изменения списка разрешённых переменных окружения.
- Rustfmt test spacing нормализован; Windows argv regression остаётся в коде.
- Проверка компиляции, cargo test и Clippy ожидает нового CI на актуальном HEAD.


## DEV319.1.6 — отдельный быстрый Rust CI

- Добавлен workflow rust-supervisor-ci.yml для push в runtime/rust-supervisor-dev295 при изменении Rust crate или самого workflow.
- Он независимо запускает cargo fmt, cargo test --all-targets и cargo clippy --all-targets -- -D warnings на Ubuntu и Windows.
- Отдельная concurrency group rust-supervisor-${{ github.ref }} не зависит от полной Python/C acceptance matrix. Полный repository CI остаётся обязательным и не заменяется этим быстрым контуром.
- Результат первого запуска ожидается; до зелёного Linux/Windows CI DEV319.1 не принимается.


## DEV319.1.7 — rustfmt correction from dedicated CI

- Первый запуск отдельного Rust CI (#1, Linux/Windows) остановился на cargo fmt --check. Ошибок компиляции или тестов в этом запуске ещё не было: formatting gate завершился первым.
- По фактическому rustfmt diff исправлены match-arm commas в lib.rs и все форматные расхождения process_host.rs (allowlist, Windows API imports, pipe handles, attribute list, argument quoting и Windows fixture path).
- Следующий запуск отдельного Rust CI должен пройти formatting gate и перейти к compile/tests/Clippy. Production readiness не заявляется.


## DEV319.1.8 — отдельный Rust CI прошёл Linux и Windows

- Dedicated workflow run #5 / ID `46277064468` на актуальном code HEAD `1112521c0d8deb070d4056c81ffd8f7d9d7c6b17` завершился **success на Linux и Windows**.
- Ubuntu: `cargo fmt -- --check` — PASS; `cargo test --all-targets` — **20 passed, 2 ignored, 0 failed**; Clippy `-D warnings` — PASS.
- Windows 2025: `cargo fmt -- --check` — PASS; `cargo test --all-targets` — **21 passed, 2 ignored, 0 failed**; Clippy `-D warnings` — PASS.
- В логах обоих jobs нет compiler warnings/errors. Проверены Windows creation-time Job assignment, restricted inherited stdio handles, Unicode allowlist environment, command-line quoting tests и существующие process/IPC regressions.
- Это закрывает Rust crate compile/test/format/Clippy acceptance на двух ОС для текущего среза. Это **не** закрывает весь S1: Linux cgroup v2, resource limits, OS identity hardening, executable TOCTOU и отдельный Windows descendant acceptance остаются открытыми. Также ещё нет authenticated READY handshake и Local Core API.
- Полный AVIC Python/C acceptance matrix остаётся обязательным отдельным gate. PR #32 остаётся Draft.

## DEV319.1.9 — Windows descendant acceptance fixture correction

- Повторный Windows CI выявил, что тестовый PowerShell сценарий не создаёт PID marker; это было зафиксировано как failure, а не как успешная containment acceptance.
- Fixture упрощён и дополнен диагностикой stderr/раннего завершения процесса, чтобы отделить проблему запуска скрипта от проблемы Job Object.
- Удалён неиспользуемый Windows-only import, выявленный компилятором.
- Новый Windows/Linux CI обязателен; до его завершения descendant containment не считается принятым.

## DEV319.1.10 — rustfmt после диагностики Windows descendant fixture

- На новом Rust CI Linux обнаружен единственный formatting diff в диагностике PID marker; форматирование исправлено по фактическому rustfmt выводу.
- Это formatting-only correction; логика запуска Worker/Job Object не менялась.
- Требуется новый Linux/Windows Rust CI; предыдущий Linux job остановился на cargo fmt gate, поэтому тесты и Clippy на этой ревизии ещё не подтверждены.
