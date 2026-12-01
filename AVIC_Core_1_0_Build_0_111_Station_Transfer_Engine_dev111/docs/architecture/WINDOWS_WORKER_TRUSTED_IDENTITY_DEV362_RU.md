# DEV362 — Windows Trusted Worker Identity, Registry ACL и same-object launch contract

Дата: 01.12.2026  
Статус: обязательный implementation contract; **не является runtime implementation и не снимает Windows blocker**.  
Область: Rust Supervisor, Worker Registry, Windows process host и Worker Named Pipe admission.

## 1. Цель и границы

Исключить подмену Worker executable/registry между проверкой и запуском, а также PID reuse и повторное использование PID при Named Pipe admission.

Нормативная архитектура не меняется:

- Rust Supervisor — единственный владелец Windows process lifecycle C Workers.
- C Workers остаются изолированными процессами; Python AVIC Core не запускает и не завершает их.
- Worker Registry и executable trust проверяются Supervisor до запуска.
- Worker Named Pipe admission проверяет тот же process identity, который Supervisor закрепил при старте.
- Control Plane и telemetry Data Plane не смешиваются. Этот контракт не переносит telemetry через Supervisor и не добавляет Worker доступ к WAL/historian.

## 2. Текущая проблема — подтверждённый source audit

В текущем `process_host.rs`:

1. `VerifiedExecutable::verify` canonicalize-ит путь и вычисляет SHA-256 через `File::open(path)`, но не удерживает проверенный файловый объект.
2. Windows `WorkerProcess::process_identity` получает creation time через сохранённый process handle, получает image path через `QueryFullProcessImageNameW`, затем повторно открывает image path для SHA-256.
3. Windows `verify_process_identity` повторяет path-based reopen после проверки PID/creation time.

Это не доказывает, что hash принадлежит тому же file object, который был проверен до запуска или отображён в процессе. Совпадение canonical path, PID и digest, вычисленного после повторного открытия пути, не закрывает TOCTOU.

В текущем `worker_registry.rs` есть path containment и Unix owner/mode checks, но нет полноценной Windows handle-based проверки owner SID, protected DACL, inherited ACE, effective access и reparse point.

## 3. Обязательная цепочка доверия

`Protected Installer Policy → Registry Handle → Worker Root Handle → Executable Handle → CreateProcessW suspended → Process Handle Identity → Named Pipe Admission`

Каждый переход fail-closed. Нельзя подменять доказательство одного уровня строкой пути или PID другого уровня.

### 3.1 Registry file

- Открывать registry через Windows handle с `FILE_FLAG_OPEN_REPARSE_POINT`; не следовать reparse point до проверки.
- Проверять file type, reparse attributes/tag, volume serial + file ID через handle, canonical final path через `GetFinalPathNameByHandleW`.
- Читать и хешировать registry из того же открытого handle; digest должен быть закреплён в доверенной установочной конфигурации, а не получен из того же изменяемого registry.
- Получать security descriptor через `GetSecurityInfo`; проверять точный Owner SID, наличие DACL, `SE_DACL_PROTECTED`, ACE flags и отсутствие запрещённых inherited write ACE.
- Проверять effective rights Worker SID и иных непривилегированных principals через Windows access-check semantics (включая `GetEffectiveRightsFromAclW` либо эквивалентный корректный AccessCheck путь). Простого поиска ACE по строке SID недостаточно.
- Держать handle открытым на протяжении загрузки и валидации registry; повторное открытие пути между проверкой и чтением запрещено.

### 3.2 Worker root и executable

- Открывать worker_root и каждый компонент пути через handle-based traversal без следования reparse point; отвергать junction, symlink, mount-point и иные reparse substitutions.
- Проверять final path, volume/file ID и тип объекта через handle; проверять owner SID, protected DACL, inherited ACE и effective write/delete access.
- Executable открывать с `FILE_FLAG_OPEN_REPARSE_POINT` и share policy, которая не допускает concurrent write/delete/rename в течение verify → launch. Если уже существующий handle делает такую блокировку невозможной, запуск запрещён.
- `verified_handle_sha256` читает bytes из удерживаемого handle, а не открывает path повторно.
- Проверенный executable handle должен оставаться живым до успешного создания процесса и подтверждения process image identity. Нельзя вернуть только `PathBuf` и закрыть handle до `CreateProcessW`.
- `CreateProcessW` запускается suspended. До ResumeThread Supervisor проверяет process ID, creation time, фактический image path и file identity (volume + file ID) против удерживаемого executable handle, затем применяет Job Object containment. Любое несовпадение — terminate + wait/reap, без ResumeThread.
- Учитывать ограничения Windows loader и файловых share modes явно. Если выбранный механизм не может доказать, что процесс отображает тот же объект, он не принимается как same-object guarantee; нужен более строгий launch mechanism либо запрет запуска.

### 3.3 Process identity и Named Pipe

Типизированная identity, созданная Supervisor из исходного retained process handle, должна содержать как минимум:

- PID из `GetProcessId(process_handle)`;
- creation time из `GetProcessTimes(process_handle)`;
- executable SHA-256, полученный из same-object verified image identity;
- file identity (volume serial + file ID) для аудита/сравнения объекта.

На Named Pipe admission:

1. Получить client PID через `GetNamedPipeClientProcessId`.
2. Открыть process handle для этого PID.
3. Повторно получить PID через `GetProcessId` на открытом handle и проверить равенство ожидаемому PID.
4. Получить process creation time через `GetProcessTimes`; сравнить с зарегистрированным token.
5. Получить image identity процесса и проверить executable digest + file identity по утверждённой same-object процедуре.
6. Только после всех проверок сравнивать Worker binding (Worker ID, Generation, Epoch/session) и принимать frame.

PID alone, TokenUser SID alone, image path alone или digest из path reopen не являются достаточным доказательством. Ошибка API, access denied, недоступная identity или mismatch приводят к отказу admission и quarantine согласно lifecycle policy.

## 4. Обязательные API boundaries

Реализация должна предоставить проверяемые функции (имена согласованы с Architecture Gate):

- `verify_windows_registry_file_handle(...)`
- `verify_windows_worker_root_handle(...)`
- `verify_windows_executable_handle(...)`
- `verified_handle_sha256(...)`
- `verify_worker_process_identity(...)`

Они должны принимать/передавать владение проверенными handle-объектами, а не только строки путей. Нельзя добавлять пустые token-only wrappers для удовлетворения grep gate.

Тип `VerifiedExecutable` на Windows должен удерживать RAII handle и доказанную file identity; `Clone` через повторное открытие path запрещён. Registry loader должен сохранять проверенные объекты достаточно долго, чтобы устранить verify/use gap. Production launch path не должен обходить этот тип через `WorkerSpec.executable: PathBuf`.

## 5. Mandatory negative and race tests

Тесты должны работать на реальном Windows runner; mock-объекты могут дополнять, но не заменять OS acceptance.

- `rejects_registry_reparse_point`: symlink/junction/reparse registry.
- `rejects_registry_owner_sid_mismatch`: чужой owner SID.
- `rejects_unprotected_registry_dacl`: DACL без protected flag.
- `rejects_inherited_worker_write_ace`: inherited write ACE.
- `rejects_effective_worker_write_access`: effective write/delete rights Worker SID.
- `rejects_executable_replacement_between_verify_and_launch`: попытка rename/replace/write между verify и CreateProcess; запуск либо блокирует replacement, либо завершается fail-closed.
- `rejects_named_pipe_pid_reuse`: тот же PID, другой process creation time.
- `rejects_named_pipe_process_start_token_mismatch`: creation time не совпадает.
- `rejects_named_pipe_executable_hash_mismatch`: другой executable image.
- Дополнительно: file ID/volume mismatch, reparse worker_root component, DACL race, registry replacement, process exits between identity capture and pipe admission, access denied и forced termination/reap после failed suspended launch.

Каждый тест проверяет не только возвращённую ошибку, но и отсутствие ResumeThread/admission, отсутствие orphan process и подтверждённый reap там, где процесс уже создан.

## 6. Acceptance gates

Windows readiness запрещено объявлять, пока одновременно не выполнено всё:

1. Registry, worker_root и executable проверяются по handles и ACL.
2. SHA-256 считается по удерживаемому handle.
3. Тот же verified executable object используется для launch; path reopen не участвует в trust decision.
4. После CreateProcess suspended фактический process image подтверждён по process handle и file identity до ResumeThread.
5. Named Pipe admission связывает PID + creation time + executable identity с активным Worker binding.
6. Все перечисленные negative/race tests проходят на Windows.
7. Rust fmt, Clippy, Linux/Windows build и exact-HEAD Architecture Gate/CI проходят.

До выполнения всех пунктов: **Windows Worker launch/admission = NOT IMPLEMENTED / NOT ACCEPTED**. Draft PR не сливать.

## 7. Связь с текущими контрактами

- Не изменять IPC envelope v1 и не добавлять в него process identity: это Supervisor-side trusted binding.
- Не изменять STOP v1 correlation/lifecycle-attempt semantics. STOP_ACK подтверждает освобождение Worker resources, не физическое состояние оборудования.
- При process identity mismatch запрещено принимать STOP_ACK как доказательство корректного завершения; Supervisor выполняет fail-closed termination/reap и fencing.
- Не переносить lifecycle ownership в C Worker, Python DriverManager или Named Pipe endpoint.
- Не ослаблять Architecture Gate ради зелёного CI.
