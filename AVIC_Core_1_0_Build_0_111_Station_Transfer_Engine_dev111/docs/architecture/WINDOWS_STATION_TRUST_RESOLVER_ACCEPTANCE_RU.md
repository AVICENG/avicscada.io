# Windows Station Trust Resolver — критерии реализации и приёмки

Статус: **частичное усиление DACL выполнено; Windows resolver всё ещё fail-closed и не готов к deployment**.

## 1. Текущее состояние в PR #211

В `rust/avic-system-runtime/src/station_artifact_resolver.rs` уже есть Windows-заготовка проверки SID/DACL через native API. Однако:

- `validate_trust_root_metadata()` на Windows намеренно возвращает `windows_trust_root_handle_validation_pending`;
- `FsStationArtifactManifestResolver::resolve()` на Windows намеренно возвращает отказ;
- Windows-путь обхода каталогов относительно доверенного HANDLE и bounded file reader отсутствует;
- существующие проверки DACL не должны считаться завершённой политикой доступа: запрещение записи только для Builtin Users/Everyone недостаточно, если ACL выдаёт запись произвольному постороннему SID.

Fail-closed поведение сохраняется до завершения всех пунктов ниже. Нельзя включать Windows resolver простым удалением отказа.

## 1.1. Выполненное усиление ACL (не означает готовность resolver)

В текущей ветке дополнена проверка DACL:

- теперь write/delete rights отклоняются для **любого SID вне явного allowlist** (текущий service SID, LocalSystem, Builtin Administrators), а не только для Everyone и Builtin Users;
- generic rights отображаются через file generic mapping до проверки;
- добавлен Windows unit test с валидным custom SID `S-1-5-21`, которому выданы `GENERIC_WRITE`: ACL должен быть отклонён.
- добавлены проверки полного набора мутирующих прав: `FILE_WRITE_DATA`, `FILE_APPEND_DATA`, `FILE_WRITE_EA`, `FILE_WRITE_ATTRIBUTES`, `FILE_DELETE_CHILD`, `DELETE`, `WRITE_DAC`, `WRITE_OWNER`, а также отображения `GENERIC_ALL`.

Ограничение: эти тесты пока не подтверждены запуском на Windows runner. Кроме того, ACE/ACL validation сама по себе не закрывает HANDLE-relative traversal, reparse points, race-free reads и полную проверку security descriptor. Поэтому оба Windows fail-closed stub остаются обязательными.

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

В текущем изменении добавлена проверка owner/DACL для volume root и каждого внешнего ancestor до настроенного trust root: для ancestors допускается владелец AVIC service identity, LocalSystem или Builtin Administrators; write/delete ACE по-прежнему разрешаются только явному allowlist из проверки DACL. Сам настроенный trust root и все descendants сохраняют более строгую политику владельца AVIC service identity. Это закрывает ранее отмеченный пробел на уровне кода, но не доказывает корректность политики для всех стандартных Windows ACL: volume root и системные каталоги могут иметь владельца/ACE TrustedInstaller, поэтому реальная Windows-проверка должна подтвердить ожидаемое поведение; до этого возможен безопасный fail-closed отказ на штатной установке.

Добавлены Windows unit tests для path gate, bounded reader (чтение файла, отказ при превышении лимита, отказ для каталога вместо файла), но их выполнение ещё не подтверждено. Полная матрица Windows reparse/ACL/race acceptance tests пока не выполнена на Windows runner. Поэтому кодовая реализация reader подключена, но считать Windows deployment trust промышленно подтверждённым нельзя до Windows CI и проверки стандартных ACL на поддерживаемых версиях Windows.

## 4. Owner и DACL

Проверка выполняется для trust root, всех каталогов-потомков, файлов манифеста, подписи и публичного ключа.

- Owner каждого объекта должен совпадать с SID учётной записи, под которой работает AVIC Host. Если будет поддержан отдельный service SID, это должно быть явным отдельным режимом и тестом.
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

Windows реализация должна использовать тот же внешний контракт:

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
