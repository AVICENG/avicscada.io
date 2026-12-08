# Windows Station Trust Resolver — критерии реализации и приёмки

Статус: **Windows HANDLE-based resolver реализован и подключён к `TrustedManifestResolver`; промышленная приёмка не завершена.** PR #211 остаётся Draft. На последней проверке GitHub Windows и остальные CI jobs находились в очереди; успешное выполнение тестов ещё не подтверждено.

## 1. Текущее состояние в PR #211

В `rust/avic-system-runtime/src/station_artifact_resolver.rs` Windows-путь уже не является fail-closed stub:

- `validate_trust_root_metadata()` открывает и проверяет trust root через Windows HANDLE backend;
- `FsStationArtifactManifestResolver::resolve()` использует HANDLE-relative открытие каталогов и файлов;
- `manifest.sig`, `manifest.json` и `keys/*.pub` читаются через bounded reader; path-based fallback отсутствует;
- после чтения применяются общие digest, trusted-key ID, Ed25519 `verify_strict`, строгая схема, WorkerScope, profile и generation проверки;
- доверенная identity создаётся только после успешной аутентификации manifest.

Реализация кода не равна подтверждённой поддержке всех Windows ACL/filesystem конфигураций. До прохождения Windows CI и отдельной приёмки на поддерживаемых Windows 10/11 и Windows Server deployment trust остаётся **не сертифицированным для промышленной эксплуатации**.

## 1.1. Выполненная реализация и проверки

В текущей ветке реализованы:

- HANDLE-relative traversal от volume root с удержанием HANDLE всех ancestors до проверки trust root;
- reparse-point rejection для symlink/junction и других reparse объектов;
- проверка owner/DACL на открытых HANDLE, включая allowlist для service SID, LocalSystem, Administrators и TrustedInstaller в соответствующих уровнях политики;
- bounded file reader с exclusive share mode, проверкой file ID, размера, hard-link count и metadata до/после чтения;
- Windows tests для SID/DACL policy, мутирующих file rights, symlink, junction, hard link и блокировки параллельной записи/переименования;
- шесть тестов криптографической границы (валидная подпись, изменённый manifest, неизвестный key ID, неверный digest, stale signature, неверные signature/public-key lengths) теперь исполняются и на Windows, а не только на Unix;
- дополнительные интеграционные тесты, которые назначают BUILTIN\\Users реальное NTFS право Modify через `icacls.exe` для каталога и artifact-файла и требуют отказа.

- Добавлены два Windows end-to-end теста `FsStationArtifactManifestResolver::resolve()`: успешное чтение `keys/*.pub`, `manifest.sig` и `manifest.json` с проверкой SHA-256/Ed25519 и выдачей `VerifiedStationArtifactIdentity`; отдельный отрицательный тест отклоняет корректно подписанный manifest с чужим `driver_instance_id`.\n\nПока не подтверждено: фактический результат исполнения всего набора на Windows runner; совместимость консервативной ACL-политики с чистыми установками Windows, антивирусами и индексаторами; поддержка всех целевых файловых систем и Windows Server вариантов. Дополнительно проверяется отказ для `manifest_id` с `../` до открытия файловой системы. Добавлен параметризованный end-to-end тест отказа при несовпадении каждого из трёх уровней scope: Installation, Project и Station. Также добавлен end-to-end тест с изменённым байтом Ed25519 detached signature: digest манифеста остаётся корректным, но resolver обязан вернуть `station_manifest_signature_invalid`. Для запуска Worker добавлен отдельный Supervisor entry point `start_deferred_for_staged_deployment`: он принимает только staged-запись из durable journal и resolver-minted `VerifiedStationArtifactIdentity`, сверяет Installation/Project/Station/Generation и Driver Instance ID со scope Worker до создания процесса. Тесты проверяют отказ при устаревшем поколении, чужом Driver Instance и фазе не `Staged`. Обычные `start`/`start_deferred` остаются низкоуровневыми API; production deployment обязан пользоваться gated entry point. Production Host Control staged-start теперь также переведён на per-Worker gate `start_deferred_for_verified_artifact`: resolver-minted identity сохраняется вместе с ProvisionedManifestState, а перед spawn повторно сверяются Artifact ID, Artifact Generation и полный WorkerScope. Для Modbus RTU проверка выполняется до захвата serial lease и запуска процесса. Это закрывает прежний прямой вызов обычного `start_deferred` в `StagedStartDriverInstance::begin`. Gate на уровне Station-wide Deployment Journal остаётся отдельным следующим этапом; per-Worker gate не объявляется заменой полной транзакции развертывания станции.

## 2. Требуемая модель доверия

Trust root задаётся только конфигурацией процесса Rust Host при старте. Пути, ключи и корневые каталоги не принимаются из IPC, Worker manifest или проекта.

Ожидаемая структура:

```text
<trust-root>/
  keys/
    <key-id>.pub
  station-artifacts/
    <installation-id>/
      <project-id>/
        <station-id>/
          <manifest-id>/
            manifest.json
            manifest.sig
```

Каждый компонент идентификатора проходит существующий `validate_artifact_identifier()`. Никакие пользовательские сегменты пути не конкатенируются в абсолютный путь и не открываются повторно через обычный path-based API после проверки.

## 3. HANDLE-relative traversal

Реализовать отдельный Windows backend, который:

1. Открывает корень тома/каталога и получает HANDLE, пригодный для дальнейшего относительного открытия.
2. Каждый следующий компонент открывает относительно HANDLE родителя через native `NtCreateFile` / эквивалентный безопасный API с `RootDirectory`.
3. Для каталогов требует directory object, для файлов — обычный disk file; проверяет `FileAttributeTagInformation` и отклоняет любой reparse point, включая symlink и junction.
4. Не делает проверку пути через `std::fs::metadata`, а затем отдельное открытие по строковому пути: такая последовательность оставляет TOCTOU окно.
5. Владение HANDLE оформляет RAII; ошибки native API переводит в стабильные внутренние коды без раскрытия чувствительных путей.
6. Повторно проверяет тип, reparse state и security descriptor уже открытого объекта.

Запрещено следовать reparse point даже если его конечная цель находится внутри trust root: политика должна быть простой и однозначной.

### 3.1. Зафиксированный native API contract

Базовый механизм обхода — `NtCreateFile` из user mode через `windows-sys`/NT API:

- первый HANDLE открывается на локальный volume root через absolute NT path вида `\\??\\C:\\`; далее каждый компонент заданного trust root открывается отдельным native-вызовом;
- текущий предварительный path gate принимает только локальный абсолютный drive path (`X:\\...`), отклоняет UNC/device namespace, drive-relative пути, `.`/`..`, ADS (`:` внутри компонента), trailing dot/space, reserved DOS device names и компоненты длиннее 255 UTF-16 code units; это только lexical gate, не доказательство доверия к объектам;
- каждый следующий сегмент — ровно один проверенный компонент имени, открываемый относительно HANDLE родителя через `OBJECT_ATTRIBUTES.RootDirectory`; поскольку `ObjectName` содержит один компонент, промежуточного path traversal в этом вызове нет;
- `RootDirectory` должен ссылаться на directory HANDLE, полученный предыдущим native open; не заменять его повторным открытием строкового Win32 path;
- использовать `FILE_OPEN` (без create/overwrite), один компонент имени за вызов, `FILE_OPEN_REPARSE_POINT` и `OBJECT_ATTRIBUTES.RootDirectory`; UNC/device namespace и неоднозначные компоненты пути отклоняются до native open;
- не комбинировать `FILE_DIRECTORY_FILE` с `FILE_OPEN_REPARSE_POINT`: опубликованный контракт `NtCreateFile` не включает эту комбинацию в список совместимых CreateOptions;
- для каждого компонента использовать type-neutral open с `FILE_OPEN_REPARSE_POINT`, затем по открытому HANDLE запросить `FILE_ATTRIBUTE_TAG_INFO`; отвергать любой `FILE_ATTRIBUTE_REPARSE_POINT` и проверять ожидаемый directory/file type по метаданным HANDLE. Не полагаться на `OBJ_DONT_REPARSE` в сочетании с открытием самого reparse object;
- если файловая система/версия Windows не предоставляет требуемые semantics или query — отказ, без перехода на строковый path fallback.

Для файла использовать exclusive share mode на время проверки и чтения, минимальные read/query access rights, синхронное чтение с верхним лимитом. Не открывать manifest/key/signature с правами записи или удаления. Не использовать generic read при открытии, если он добавляет нежелательный доступ к данным; запрашивать конкретные права.

Microsoft документирует, что ненулевой `RootDirectory` заставляет интерпретировать `ObjectName` относительно directory HANDLE, а `FILE_OPEN_REPARSE_POINT` открывает сам reparse object вместо перехода по нему. Поэтому итоговая защита обязана сочетать relative open, reparse-point open semantics и проверку tag/metadata уже полученного HANDLE. Если целевая версия Windows/filesystem не поддерживает обязательный query — отказ, без path-based fallback.

Windows unit tests для lexical gate должны покрывать локальные drive paths, UNC/device namespace, drive-relative/relative paths, traversal, ADS, reserved device names, trailing dot/space и предельную длину компонента. Эти тесты не заменяют интеграционные race/reparse tests на Windows.

### 3.2. Текущий частичный backend

В PR добавлен native directory traversal и bounded file reader для Windows:

- volume root открывается абсолютным NT path; каждый последующий каталог — отдельным `NtCreateFile` относительно HANDLE родителя;
- каждый дочерний компонент открывается с `FILE_OPEN_REPARSE_POINT`, затем проверяются `FILE_ATTRIBUTE_TAG_INFO` и тип объекта;
- trust root и каталоги внутри trust root проходят owner/DACL проверку на открытых HANDLE;
- `manifest.sig`, `manifest.json` и `keys/*.pub` читаются HANDLE-relative, с exclusive share mode, ограничением размера, запретом hard links, проверкой file ID и metadata до/после чтения;
- Windows `TrustedManifestResolver::resolve()` подключён к той же digest/Ed25519/schema/scope проверке, что и Unix resolver.

Для файлов артефактов выделен отдельный HANDLE-open helper. `NtCreateFile` открывает файл с нулевым share mode: пока resolver удерживает HANDLE, параллельное открытие на запись и переименование должны отклоняться Windows. Добавлен Windows-тест на эти два сценария. Это дополнительная защита от изменения файла во время чтения; проверки размера, количества hard links, file ID и временных меток до/после чтения остаются обязательными. Результат теста ожидает Windows CI.

Добавлены Windows integration tests для отклонения symlink как конечного trust-root каталога и как промежуточного компонента пути. Добавлен тест, который создаёт hard link на файл артефакта и проверяет отказ чтения по обоим именам: файловый HANDLE должен иметь `NumberOfLinks == 1`. Эти тесты написаны, но результат Windows CI ещё должен подтвердить их выполнение.

Во время handle-relative обхода каталогов каждый открытый HANDLE предка теперь сохраняется до завершения проверки trust root. Для volume root и промежуточных каталогов используется share mode `FILE_SHARE_READ` (без разрешения параллельного открытия на запись/удаление), чтобы затруднить rename/replacement во время проверки. Это консервативная политика: если каталог занят несовместимым дескриптором, resolver должен отказать; совместимость такого режима с антивирусами, индексаторами и службами Windows требует acceptance-тестов на поддерживаемых конфигурациях.

Добавлены отдельные Windows unit tests политики владельца внешних каталогов: разрешены AVIC service identity, LocalSystem и Builtin Administrators; BUILTIN\\Users отклоняется. Это проверяет именно allowlist owner SID, но не заменяет тестирование реальных ACL файловой системы и не доказывает приемлемость TrustedInstaller.

Внешние ancestors до настроенного trust root проходят отдельную owner/DACL проверку: допускаются AVIC service identity, LocalSystem, Builtin Administrators и TrustedInstaller; write/delete ACE разрешаются только principals из явного allowlist. Сам настроенный trust root и его descendants проходят `verify_handle_security()`: владелец должен быть AVIC service identity либо TrustedInstaller, а DACL проверяется отдельно. Эта политика консервативна и пока не доказывает совместимость со всеми стандартными ACL: фактическое поведение на чистой Windows-инсталляции, включая ACL volume root и системных каталогов, должно быть подтверждено Windows CI и acceptance на поддерживаемых конфигурациях.

Добавлены Windows unit tests для path gate, bounded reader (чтение файла, отказ при превышении лимита, отказ для каталога вместо файла), но их выполнение ещё не подтверждено. Полная матрица Windows reparse/ACL/race acceptance tests пока не выполнена на Windows runner. Поэтому кодовая реализация reader подключена, но считать Windows deployment trust промышленно подтверждённым нельзя до Windows CI и проверки стандартных ACL на поддерживаемых версиях Windows.

## 4. Owner и DACL

Проверка выполняется для trust root, всех каталогов-потомков, файлов манифеста, подписи и публичного ключа.

- Для внешних ancestors применяется отдельная owner policy: допускаются AVIC service identity, LocalSystem, Builtin Administrators и TrustedInstaller; DACL каждого такого объекта всё равно проходит строгую проверку write/delete principals.
- Для настроенного trust root и его descendants применяется более строгая owner policy, реализованная в `verify_handle_security()`; перечень разрешённых владельцев должен оставаться синхронизирован с кодом и тестами.
- Null DACL и некорректный/нечитаемый security descriptor запрещены.
- ACE разбираются с проверкой границ, типов, флагов и canonical order; для стандартных DACL ACE допускаются только флаги наследования (`0x1f`), неизвестные/audit-флаги отклоняются.
- Запись, удаление, изменение DACL и смена владельца разрешены только доверенной service identity и явно разрешённым системным административным principals согласно зафиксированной политике.
- Нельзя считать любой неизвестный SID безопасным только потому, что он не является Everyone или Builtin Users.
- Generic rights сначала отображаются в file-specific rights; проверяется итоговая маска, включая DELETE, FILE_DELETE_CHILD, WRITE_DAC и WRITE_OWNER.
- Неизвестные/неподдержанные ACE types, object ACE, callback ACE или неоднозначные флаги отклоняются до тех пор, пока для них не определена и не протестирована безопасная семантика.

Необходимо проверить реальный Windows ACL порядок и deny semantics; простая проверка наличия allow ACE не заменяет проверку эффективного доступа.

### 4.1. TrustedInstaller на Windows

Для Windows-каталогов установки добавлена отдельная проверка фиксированного SID службы `NT SERVICE\\TrustedInstaller` (`S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464`). Он допускается как владелец защищённого объекта и как субъект ACL с правами записи наряду с AVIC service SID, LocalSystem и Builtin Administrators. Это не расширяет доверие на `Users`, `Everyone` или произвольные локальные/доменные SID. SID собирается из фиксированных sub-authorities и проходит структурную и native Windows-проверку. Добавлены тесты владельца и ACL grant; совместимость с фактическими ACL Windows должна быть подтверждена `windows-2025` CI и приёмкой на чистой Windows-инсталляции.

## 5. Bounded read и защита от гонок

Для каждого файла:

- Открывать с минимальными правами чтения и без разрешения на запись/удаление через share mode, достаточный для исключения конкурентной модификации на время чтения.
- Проверять regular disk file, размер до чтения и верхние лимиты: подпись 4 KiB, публичный ключ 64 ASCII hex bytes, manifest до `MAX_STATION_MANIFEST_BYTES`.
- Читать не более `max_bytes + 1`; проверять точное число прочитанных байтов.
- Снимать metadata до и после чтения с одного и того же HANDLE: file ID, размер, timestamps и тип объекта. Любое изменение — отказ.
- Не использовать unbounded `read_to_end` без предварительного и повторного контроля размера.
- Проверять lowercase hex публичного ключа и точную длину, как в существующем Unix resolver.
- После чтения сохранять текущий порядок: digest exact bytes → trusted key ID → Ed25519 verify_strict → JSON parse/strict schema → WorkerScope/profile/generation checks.

## 6. Публичный контракт

Windows реализация использует тот же внешний контракт:

`TrustStoreConfig::new()` → `FsStationArtifactManifestResolver::new()` → `TrustedManifestResolver::resolve()`.

Нельзя создавать отдельную Windows политику доверия или ослаблять проверку подписи/идентичности по сравнению с Unix. Различаться могут только платформенные примитивы файловой системы.

Ошибки остаются fail-closed и маппятся в стабильные коды `ArtifactResolveError::as_code()`. Не добавлять fallback на обычный `std::fs::read`.

## 7. Обязательные Windows acceptance tests

Минимальная матрица на настоящем Windows runner:

1. Валидный trust root, корректный service owner/DACL, signed manifest — принимается.
2. Неправильный owner у trust root, каждого уровня каталога, manifest, signature и public key — отклоняется.
3. Null DACL, broad write ACE, посторонний пользовательский SID с write/delete, WRITE_DAC/WRITE_OWNER — отклоняются. На Windows CI дополнительно проверяются реальные NTFS ACL: `icacls.exe` выдаёт BUILTIN\\Users (`S-1-5-32-545`) право Modify отдельно на trust root и на artifact-файл; оба случая должны быть отклонены resolver.
4. Symlink, junction и reparse point на любом уровне пути — отклоняются. Windows unit/integration tests отдельно проверяют symlink и junction как в конечном trust-root компоненте, так и в ancestor-компоненте; junction создаётся штатной командой `mklink /J`, не требующей привилегии создания symlink.
5. Каталог вместо файла, файл вместо каталога, device/non-disk object — отклоняются.
6. Файл больше лимита, усечённый файл, файл изменённый во время чтения — отклоняются.
7. Подмена manifest/signature/key, неверный digest, неизвестный key ID, неверная Ed25519 подпись — отклоняются.
8. Попытка заменить каталог/файл между открытием родителя и открытия дочернего объекта не меняет объект, проверяемый resolver; проверяется handle-relative traversal.
9. Корректный WorkerScope, профиль и generation проходят; любой mismatch отклоняется.
10. Повторное разрешение после перезапуска процесса сохраняет те же правила доступа.

Тесты должны работать на Windows CI, а не только компилироваться под `cfg(windows)`. Отдельно проверить Windows 10/11 и Windows Server, если они входят в поддерживаемую матрицу поставки.

## 8. Критерий готовности

Windows deployment trust считается реализованным только когда:

- все перечисленные тесты реально исполняются и проходят на Windows runner;
- `TrustedManifestResolver::resolve()` больше не содержит fail-closed stub и реально читает все trust files через проверенные HANDLE;
- все компоненты пути, включая ancestors, проходят owner/DACL и reparse validation; отсутствует path-based fallback и незащищённое повторное открытие;
- Architecture Gate подтверждает одинаковый контракт доверия для Unix и Windows;
- тесты PR #211 зелёные.

До этого Windows является обязательной целевой платформой AVIC, но именно этот путь проверки артефактов остаётся **не готовым к промышленному deployment**.

## 9. Сверка с Niagara Platform Guide и статус сквозных тестов

Сверка выполнена по разделу Station Copier / Station Transfer Wizard Niagara Platform Guide (редакция документа от 12 марта 2025 года):

- Niagara проверяет зависимости модулей на целевой платформе до переноса; если требуется commissioning/core upgrade, обычный перенос останавливается и предлагается Commissioning Wizard. AVIC должен делать аналогичный dependency/preflight gate для версий Station Runtime, C Worker profiles, ABI/IPC contract и platform capabilities. Подпись манифеста подтверждает происхождение артефакта, но сама по себе не доказывает совместимость целевой платформы.
- Niagara показывает состав переноса, missing modules/versions, итоговый review, прогресс и итоговые статусы операций; после переноса предлагает открыть Application Director и изучить station log. В AVIC этому должны соответствовать Transfer Preflight, неизменяемый deployment plan, Stage/Activate progress, per-worker readiness/health и post-activation журнал.
- Niagara различает backup и install: при backup работающая станция сохраняется перед копированием; при install может требоваться остановка станции, перенос файлов и последующий запуск. В AVIC Station Deployment Package нельзя смешивать со Station Backup Archive и Platform Recovery Bundle.
- Niagara предупреждает, что rename уже интегрированной станции может нарушить связи NiagaraNetwork и proxy points. AVIC должен аналогично считать Station ID стабильной идентичностью, а rename выполнять как отдельную контролируемую операцию с проверкой ссылок, а не как простое переименование каталога.

Ссылки на первичные разделы руководства: Station Copier dependencies check и Transfer Wizard review/progress (Niagara Platform Guide, страницы 138–148).

### Реализация первого слоя Station Transfer Preflight

В Rust System Runtime добавлен отдельный read-only evaluator `station_transfer_preflight`:

- сверяет минимальную версию Station Runtime и major Runtime API;
- проверяет, объявлена ли целевая ОС в списке поддерживаемых платформ пакета (Windows/Linux);
- для каждого Worker проверяет наличие ровно одного требуемого protocol/profile, минимальную версию и IPC ABI major;
- блокирует перенос, если target не поддерживает атомарное переключение generation или не может подтвердить готовность Worker;
- возвращает структурированный отчёт с кодами Blocker/Warning; несовместимость не маскируется предупреждением.

Добавлены тесты совместимого target, отсутствующих зависимостей, несовпадения API/version/ABI, неоднозначного Worker profile, неподдерживаемой ОС и отсутствия generation switch/readiness attestation.

**Ограничение текущего шага:** evaluator пока не подключён к `StationDeploymentJournalStore::stage()` и не извлекает requirements автоматически из подписанного Station Deployment Package. Его входные структуры должны заполняться только доверенным package verifier и target platform agent; пока эта связка не реализована, отчёт нельзя считать production deployment gate. Следующий шаг — включить compatibility requirements в подписанный envelope, получить target facts от Supervisor и сделать preflight обязательным перед Stage. Это сохраняет Niagara-подобный порядок: dependency check → review → transfer, а не Stage на основании одного лишь факта валидной подписи.

### Обязательная связь Preflight с подписанным Deployment Envelope

Требования совместимости теперь входят в `StationDeploymentEnvelopePayload` как `transfer_requirements`. После вызова `with_transfer_requirements()` меняются digest и Envelope ID; подпись Ed25519 покрывает и эти требования. Таким образом, список поддерживаемых ОС, минимальная версия Station Runtime, Runtime API major, Worker protocol/profile/version и IPC ABI не могут быть незаметно подменены после подписи.

В `StationDeploymentJournalStore` добавлен публичный вход `stage_after_preflight(signed, target)`:

1. проверяет подпись deployment authority;
2. требует наличие подписанных transfer requirements и совпадение Station ID;
3. сравнивает их с возможностями target;
4. при любом Blocker возвращает структурированный список кодов и не пишет Stage-запись в журнал;
5. только при совместимости выполняет обычный durable Stage.

Низкоуровневый тестовый путь Stage не экспортируется как production API. Факты `target` должны поступать от доверенного Rust Supervisor/platform agent; Workbench не должен иметь возможности прислать их как произвольные значения. На этом шаге сам канал Supervisor → journal ещё не интегрирован и не аутентифицирован отдельным target attestation, поэтому сквозной production deployment пока не объявляется готовым.

Добавлены тесты: несовместимый Runtime API блокирует Stage без изменения sequence/journal; совместимая цель проходит Stage; повреждение подписанных требований отклоняется до Stage. Это закрепляет Niagara-порядок Dependency Check → Transfer Review → Stage, а не только отдельный read-only отчёт.

### Обновлённая матрица сквозного resolver

Windows integration tests в windows_resolver_integration_tests теперь реально вызывают FsStationArtifactManifestResolver::resolve() и покрывают:

1. корректный подписанный manifest — принимает и создаёт VerifiedStationArtifactIdentity;
2. изменённую detached signature — отклоняет;
3. installation/project/station scope mismatch — отклоняет;
4. manifest ID path traversal — отклоняет до открытия;
5. подписанный manifest с чужим driver instance — отклоняет;
6. правильные manifest и подпись при неправильном ожидаемом SHA-256 — отклоняет с station_manifest_sha256_mismatch.

Отдельные Windows filesystem tests покрывают ACL, symlink/junction/reparse points, hard links и конкурирующее открытие файла. Наличие теста в исходнике не означает, что он уже успешно выполнен: окончательное подтверждение даёт только зелёный Windows CI.

### Что ещё не закрыто относительно Niagara и промышленной эксплуатации

- preflight совместимости целевой платформы и зависимостей runtime/worker;
- пользовательский transfer wizard с review, progress, cancel semantics и итоговым логом;
- управление остановкой/сохранением станции и безопасным запуском после transfer;
- проверка Worker readiness до подтверждения deployment;
- полноценная интеграция resolver с Rust Supervisor и реальным deployment lifecycle.

Resolver отвечает за подлинность и целостность Worker manifest. Он не заменяет перечисленные этапы Station Transfer.


### Уточнение trust boundary Supervisor → Preflight (2026-12-08)

- `StationDeploymentJournalStore::stage_after_preflight` теперь имеет видимость `pub(crate)`, а не публичного API crate. Внешний HTTP/Workbench-код не может вызвать этот метод, передав произвольный `StationTransferTarget` через публичную поверхность Rust crate.
- Это ограничение видимости — дополнительная защита, но **не завершённая аутентификация target facts**: внутри crate вызов всё ещё должен быть сделан только из доверенной Supervisor composition root.
- В текущем Supervisor-коде уже существуют доверенный `WorkerRegistry`, `PreparedWorkerInstance`, process identity verification и взаимно аутентифицированная Supervisor ↔ Station Runtime session. Реестр содержит Worker package version, IPC contract version и capabilities. Однако это само по себе ещё не доказывает версию Station Runtime/API, фактическую готовность атомарного переключения поколения или readiness всех Workers для конкретного transfer.
- Следующий обязательный шаг — сформировать target evidence из Supervisor-owned inventory и authenticated Runtime/build metadata; отсутствующие или неоднозначные поля должны блокировать Stage. Нельзя выводить эти значения из UI, неподписанного HTTP body или простого наличия Worker в registry.
- Сверка с Niagara Station Transfer Wizard: Dependency Check должен завершаться до Review/Stage; AVIC дополнительно проверяет Worker package/IPC ABI и generation/readiness guarantees. Текущая реализация остаётся **PRE-DEPLOYMENT FOUNDATION / NOT PRODUCTION ACCEPTED**.


### Supervisor-owned Worker inventory evidence (2026-12-08)

- Host Control `list_workers` и `worker_status` теперь дополняют lifecycle status данными только из Host-loaded immutable `WorkerRegistry`: `driver_id`, `package_version`, `package_sha256`, `ipc_contract_version`, declared capabilities, runtime profile и critical flag.
- Lifecycle state по-прежнему читается непосредственно из единственного `WorkerSupervisor`; package identity/capabilities — из доверенного локального registry, а не из HTTP/Workbench payload и не из неподтверждённого Worker сообщения.
- Для Worker, отсутствующего в trusted registry, возвращается `registered=false`; метаданные не синтезируются.
- Это первый read-only evidence slice для Station Transfer Dependency Check. Он **не** является полным `StationTransferTarget`: текущая реализация не выдаёт доказанную версию Station Runtime/API, profile binding конкретного deployment и гарантию atomic generation switch. Эти поля остаются unknown/unsupported и должны блокировать Stage.
- Host Control transport обязан сохранить существующие OS peer authentication, ACL, frame bounds и single-owner queue. Не публиковать эти сведения как deploy-authoritative через произвольный Workbench endpoint.
- Niagara comparison: аналог Dependency Check получает список реально установленных platform modules; AVIC теперь может показать pinned Worker package/IPC identity из Supervisor registry, но ещё требует Runtime/API compatibility metadata и transfer readiness evidence.


### Exact Station-scoped DriverInstance inventory (2026-12-08)

- `HostInstanceTable::station_instance_inventory(installation_id, project_id, station_id)` формирует ограниченный список только для точной тройки Installation/Project/Station. Wildcard и пустые идентификаторы запрещены; предел — 512 DriverInstance.
- Запись связывает `driver_instance_id` с Supervisor-prepared `worker_id`, trusted `profile_id`, Artifact Generation, instance lifecycle state, package version/hash, IPC contract version, declared capabilities и точным attached manifest ID/SHA-256/point count. Также виден факт прикреплённой Runtime session.
- Новый read-only Host Control operation `station_worker_inventory` требует все три scope ID. Если HostInstanceTable не подключена, ответ fail-closed: `durable_instance_state_unavailable`.
- Это связывает package inventory с конкретной Station и DriverInstance, но ещё не подтверждает, что целевой Station Runtime той же Generation активен и совместим по Runtime/API. Наличие attached session отражает Host table state; не является самостоятельным свежим health/readiness attestation. Preflight обязан отдельно запросить authenticated Runtime health/capability evidence.
- Niagara comparison: это AVIC-эквивалент более точного dependency inventory внутри Station Transfer Dependency Check. В отличие от одного списка установленных модулей, AVIC привязывает каждый Worker к DriverInstance, Station, Artifact Generation и подписанному/проверенному manifest.



### Station Runtime Identity Snapshot (2026-12-08)

- Владелец Station Runtime теперь выдаёт `StationRuntimeIdentitySnapshot` через bounded owner queue: schema version, фактический Cargo package version Runtime, отдельный Runtime API major, отдельную версию Worker Control Protocol, Station ID, Generation, lifecycle state и sealed `StationDeploymentIdentity` (если Runtime был запущен с проверенным deployment manifest set).
- Snapshot также объявляет только уже существующие control capabilities: `station-control.v1` и `point-snapshot.v1`.
- Поле `readiness` намеренно возвращает `NotEvaluated`. Состояние `Running` и успешный ответ owner queue не означают, что все Station dependencies готовы к эксплуатации. Readiness должна рассчитываться отдельно по dependency policy / Startup Grace и подтверждаться для текущего Artifact ID + Generation.
- Runtime API major не выводится из `CONTROL_PROTOCOL_VERSION`: это разные контракты. Runtime version берётся из версии самого Cargo package, а не от Host или Workbench.
- Snapshot по-прежнему доступен через in-process `StationRuntimeControlClient`; межпроцессный Supervisor↔Runtime identity query ещё не реализован. Разрыв между Worker manifest-set fingerprint и Station Artifact ID закрыт на уровне sealed identity: `VerifiedStationManifestSet::seal_deployment_identity_for_signed_envelope(...)` сначала проверяет Ed25519 подпись Deployment Envelope отдельным deployment-authority trust map, затем сверяет Installation/Project/Station/Generation, SHA-256 точного Worker manifest set, manifest/point counts и вложенный Station Artifact ID. Только после всех проверок `StationDeploymentIdentity` получает `station_artifact_id`. `StationRuntimeNode` теперь отказывается поднимать платформенный UDS/Named Pipe endpoint, если точный Station Artifact ID не связан с identity. Добавлены positive и tamper-rejection tests для этой границы. Это ещё не удалённая аттестация: Runtime identity пока не передаётся Supervisor через authenticated session, не содержит рассчитанной readiness, а target capability/readiness evidence не интегрированы в production Stage composition root. До завершения этого этапа Preflight обязан блокировать Stage при отсутствии удалённого подтверждения точного Artifact ID + Generation и dependency readiness.

### Supervisor ↔ Station Runtime Identity channel: scope boundary (2026-12-08)

- Existing `SupervisorSessionHandshakeAuthority` and platform UDS/Named Pipe connectors establish a mutually authenticated session whose `SessionContext` is deliberately Worker-scoped: Station ID, Worker ID, DriverInstance ID, Worker Artifact ID, Generation, Epoch, session ID and control revision are all mandatory.
- Existing `ControlEnvelope` is likewise Worker-scoped and binds every frame to those exact fields plus capability digest, sequence, deadline and session HMAC. It is not correct to reuse a Worker session as a generic Station-management identity channel by inventing sentinel Worker/DriverInstance IDs or by placing Station Artifact ID in the Worker Artifact field.
- Therefore the next protocol slice must introduce an explicit **Station-scoped session purpose/context** rather than weaken `SessionContext` validation. It must bind Installation ID, Project ID, Station ID, exact Station Artifact ID, Generation, Runtime API major, session ID, Epoch and protocol version. Worker lifecycle/data-plane sessions remain unchanged and continue to bind exact Worker/DriverInstance identities.
- Reuse the platform security boundary (Linux UDS peer credentials; Windows Named Pipe peer SID/ACL), absolute deadline handling, replay protection and HMAC framing, but domain-separate the Station session handshake and its secret-store key purpose from Worker sessions. Do not reuse a Worker credential as a Station deployment-authority credential.
- The Station identity request/response must be read-only, bounded and correlated: Supervisor nonce/request ID, Runtime response correlation ID, strictly increasing per-session sequence, deadline, Station ID, Artifact ID and Generation. Reject stale Generation, wrong Artifact ID, wrong Station scope, replay, unknown schema/API major and expired requests. Runtime response is signed with the authenticated Station session key.
- Runtime response must be an owner-consistent snapshot. It may report lifecycle state and version/capabilities, but must report `NotEvaluated` until actual dependency readiness is evaluated. `Running`, a connected pipe, an attached Worker session or a successful handshake are not readiness evidence.
- Preflight/Stage may consume only this authenticated Station-scoped response plus Host Supervisor's trusted Worker/DriverInstance inventory. Workbench/HTTP-supplied target facts are never accepted as deployment authority.
- Current implementation status: Worker-scoped mutual authentication and bounded one-request control stream exist; Station Artifact ID is sealed from a signed envelope; **Station-scoped authentication, remote identity request/response, readiness attestation and production Stage composition-root wiring remain unimplemented**. This distinction is intentional and prevents accidental privilege expansion of the existing Worker channel.
