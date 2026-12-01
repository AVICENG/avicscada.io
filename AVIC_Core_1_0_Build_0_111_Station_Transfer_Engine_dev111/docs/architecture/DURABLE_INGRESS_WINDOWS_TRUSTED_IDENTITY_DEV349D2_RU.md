# DEV349D-2 — Trusted Windows Host Identity Contract for Station WAL

Дата: 01.12.2026  
Статус: implementation contract / no runtime enforcement in this change  
База: DEV349D-1, exact HEAD `6bb177f003a05be500b973b7f56358eb52c483d1`  
Владелец: Host Installer (identity provisioning) + Rust Station Runtime (identity enforcement)

## 1. Цель

Устранить неоднозначность между Windows identity, уже используемой Runtime Host Named Pipe, и identity, которая должна защищать Station WAL.

Сейчас Host получает `--host-sid` и `--core-sid`; Named Pipe проверяет Host через TokenUser SID. Документация Windows Service прямо говорит, что membership-only service SID из TokenGroups пока не используется. DEV349D acceptance, напротив, называет service SID предпочтительной WAL identity. Эти понятия нельзя считать взаимозаменяемыми.

Этот документ фиксирует контракт для последующей реализации. Он сам по себе не включает ACL enforcement и не снимает Windows WAL blocker.

## 2. Нормативные определения

- **Host Account SID** — SID из TokenUser текущего процесса AVIC Runtime Host. Он идентифицирует account, под которым запущен процесс.
- **Host Service SID** — service SID службы `AVICRuntimeHost`, если Installer явно включил его в service configuration и Windows поместила его в token groups. Это не TokenUser SID по умолчанию и его нельзя подтверждать сравнением со строкой TokenUser.
- **Expected Host Identity** — защищённая Installer-ом запись, содержащая ожидаемый Host Account SID и, если включён service SID, ожидаемый Host Service SID, installation ID и schema version.
- **WAL security principal** — Host Service SID при успешно включённом и проверенном service SID; иначе Host Account SID. Выбор principal должен быть зафиксирован installer policy и не может определяться самим WAL или Worker.

## 3. Выбранная последовательность внедрения

### Phase A — совместимая базовая identity

1. Сохранить текущую проверку Named Pipe: `--host-sid` сравнивается с TokenUser SID. Не менять её семантику незаметно.
2. Host должен загрузить Expected Host Identity из доверенного, ACL-protected Host configuration, связанного с installation ID и проверенным digest.
3. Runtime проверяет TokenUser SID процесса на точное совпадение с Expected Host Account SID.
4. До завершения installer provisioning WAL open на Windows остаётся fail-closed; существующий WAL нельзя считать защищённым только потому, что TokenUser совпал.
5. На этом этапе DACL должна быть выдана ожидаемому Host Account SID и проверена по открытым handles.

### Phase B — service SID hardening

1. Installer включает service SID для `AVICRuntimeHost` через SCM service configuration и проверяет сохранённую конфигурацию службы.
2. Installer сохраняет ожидаемый Host Service SID в защищённой Expected Host Identity.
3. Runtime проверяет наличие точного SID в TokenGroups текущего process token и требуемые attributes; одного имени службы или строки из аргумента недостаточно.
4. WAL DACL выдаёт минимальные права выбранному WAL security principal. Если используется service SID, Host Account SID не должен автоматически получать дополнительные права, не предусмотренные policy.
5. Если service SID отсутствует, имеет неожиданные attributes, не соответствует конфигурации SCM или identity record отсутствует/повреждён — WAL open завершается fail-closed. Автоматический downgrade к TokenUser запрещён, если installer policy требует service SID.

Phase B вводится только после отдельной acceptance матрицы для фактического service SID type и account model (virtual service account / dedicated local account). Нельзя предполагать одинаковую token layout для всех вариантов.

## 4. Trust chain и защита конфигурации

Trust chain:

`Elevated Installer / Provisioner → SCM service configuration → protected Host Identity record → Runtime token verification → WAL handle ACL verification`

Обязательные условия:

- Identity record создаётся/обновляется только elevated Installer/Provisioner.
- Runtime не может самостоятельно переписать expected SID на фактический SID процесса.
- Worker IPC, AVIC Core API, Station project и WAL contents не являются источниками ожидаемой identity.
- `--host-sid` / `--host-service-sid` в ImagePath не являются самостоятельным trust anchor. Аргументы могут использоваться как consistency check против protected record, но не как единственное доказательство.
- Digest config должен быть закреплён в trusted installation metadata; digest, переданный тем же недоверенным источником, что и изменяемый config, не создаёт trust.
- Изменение account, service SID type, service binary path или installation identity требует elevated repair/reprovisioning и повторной acceptance проверки.
- Ошибка/неоднозначность/неподдерживаемый token layout — fail-closed.

## 5. WAL open API contract

Будущий Windows open path должен получать типизированную ожидаемую identity из Host bootstrap, а не произвольную строку от Worker:

- `ExpectedHostIdentity` — неизменяемый объект, построенный только после проверки protected Host Identity record.
- `IngressJournalFileStore::open(...)` на Windows обязан требовать этот объект; не должно оставаться production overload, позволяющего открыть WAL без identity.
- Unix API сохраняет текущую owner/mode model и не получает искусственную Windows SID зависимость.
- До открытия WAL проверяется process token identity.
- После открытия WAL и parent directory проверяются owner, DACL presence, ACE/inheritance/effective access, reparse/object identity и supported filesystem policy через handles.
- Тот же проверенный handle используется для lock/read/write/flush; path reopen между validation и I/O запрещён.
- После получения exclusive lock выполняется повторная проверка object identity и security descriptor согласно DEV349D.
- Windows Runtime не создаёт отсутствующий WAL; provisioning остаётся ответственностью Installer.

Переход API должен быть атомарным по всем call sites и тестам: нельзя добавить параметр, который передаётся только в тестах, оставив production путь обходным.

## 6. Mandatory tests

### Identity/token tests
- TokenUser совпадает / не совпадает с Expected Host Account SID.
- Expected Host Service SID присутствует / отсутствует в TokenGroups.
- Неправильные SID attributes / duplicate SID entries / malformed identity record.
- Interactive user вместо service account — отказ.
- Подмена CLI SID при неизменной protected identity record — отказ.
- Подмена protected record или digest — отказ.
- Phase B: service SID type не соответствует policy — отказ без downgrade.

### Provisioning tests
- clean install создаёт service account, SCM config и protected identity record согласованно;
- повторный install/repair сохраняет WAL и не меняет identity молча;
- смена service account требует явной миграции ACL и повторной проверки;
- авария на каждом provisioning шаге оставляет Runtime в fail-closed состоянии;
- service restart/reboot сохраняет ожидаемую identity.

### WAL integration tests
- Windows WAL open без ExpectedHostIdentity не компилируется либо гарантированно возвращает fail-closed error;
- mismatched token identity не открывает/не читает/не меняет WAL;
- правильная identity + минимальная ACL принимается;
- permissive/inherited broad-principal ACL отвергается;
- validation и I/O используют один handle;
- ACL/path/object race и reparse substitution отвергаются.

Все Windows тесты должны выполняться на Windows runner с фактическими token/SCM semantics; mock token data не заменяет OS acceptance.

## 7. Architecture gates

- WAL остаётся исключительно в Rust Station Runtime.
- Rust Supervisor остаётся единственным owner lifecycle C Workers и не получает WAL/filesystem responsibilities.
- C Workers и Python AVIC Core не получают WAL path/handle/commit authority.
- Control Plane / Data Plane не смешиваются.
- Artifact ID/Generation и Station fencing не меняются.
- Command Engine OWN/LEASE/ARB/VALID, physical ACK/readback и command replay не затрагиваются.
- KNX остаётся единственным Python protocol adapter exception.
- Worker Data Plane v1.0 ACK остаётся `VOLATILE_ACCEPTED`; durable receipt/ACK не вводится.

## 8. Blockers / non-claims

Этот contract не реализует Installer, service account provisioning, SCM configuration, token verification, DACL checks или Windows handle security. Он не подтверждает power-loss durability и не разрешает Durable ACK.

DEV349D production acceptance остаётся заблокированным до реализации Phase A, затем выбранной Phase B policy, G1–G5 из DEV349D, Windows VM acceptance и exact-HEAD CI. Любая непроверенная identity модель остаётся fail-closed.

## 9. Следующий implementation slice

1. Выбрать и реализовать один поддерживаемый Windows service account model в Installer (не одновременно все варианты).
2. Сформировать protected Expected Host Identity record.
3. Добавить typed Host bootstrap identity и token verification.
4. Передать identity в единственный production WAL open path.
5. Реализовать handle-based owner/DACL/effective-access checks и fault-injection/Windows VM tests.
6. Повторить Architecture Gate и все CI на одном exact HEAD.
