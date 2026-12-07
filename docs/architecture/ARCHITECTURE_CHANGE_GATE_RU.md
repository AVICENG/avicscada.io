# Обязательная архитектурная сверка при каждом изменении AVIC

**Статус:** обязательный инженерный процесс  
**Применение:** каждый commit, PR, исправление, добавление функции, изменение конфигурации, схемы, API, протокола, теста или документации, влияющее на поведение/границы системы.

## Правило без исключений

Перед началом каждого изменения разработчик обязан сверить предполагаемое изменение с действующими архитектурными решениями AVIC. После изменения сверка повторяется по фактическому diff. Это относится и к небольшим bugfix/refactor, если они затрагивают владение, потоки данных, безопасность, состояние, время, отказоустойчивость, производительность или совместимость.

Архитектура — контрольный критерий разработки, а не документ для чтения только при крупных релизах.

## Обязательный цикл

### A. До изменения — Pre-change review

1. Определить затрагиваемые компоненты, интерфейсы, процессы и данные.
2. Найти соответствующие ADR, scope matrix, контракты, ownership rules и предыдущие решения.
3. Проверить:
   - не нарушается ли разделение Control Plane / Data Plane;
   - не появляется ли второй владелец процесса, восстановления, состояния или физических команд;
   - сохраняются ли границы HTML5 Workbench, Rust Engineering Core, Rust Supervisor, Rust Station Runtime и C Workers;
   - не смешиваются ли Host Control IPC, Worker Data/Control IPC и Station Protocol;
   - соблюдаются ли quality/timestamp/generation/sequence и правила совместимости;
   - учтены ли безопасность, права, fencing, backpressure, bounded queues и resource isolation;
   - корректны ли поведение при отказах, рестарте, потере связи, обновлении и восстановлении;
   - не блокируется ли критический цикл вспомогательными сервисами;
   - соответствуют ли изменения текущему этапу реализации и зависимостям.
4. Зафиксировать ожидаемое влияние и соответствующие разделы архитектуры в PR.

### B. Во время изменения — Architecture-aware implementation

- Не обходить архитектурную границу ради локального упрощения.
- Не создавать временный fallback, dual ownership или второй runtime без явного ADR, ограничений и плана удаления.
- Не менять публичные схемы/контракты без версионирования, проверки совместимости и тестов.
- Если обнаружено противоречие или пробел в архитектуре, остановить затронутую часть работы, описать конфликт и подготовить изменение ADR. Не маскировать конфликт кодом.
- Если архитектурное решение действительно нужно изменить, обновлять ADR и реализацию согласованно в одном PR либо в явно связанных PR с блокирующей зависимостью.

### C. После изменения — Post-change review

Проверить фактический diff против архитектуры и подтвердить:
- изменение реализует заявленную ответственность компонента;
- не возникли скрытые зависимости, обходные каналы или двойные владельцы;
- соблюдены протоколы, схемы, безопасность и failure semantics;
- добавлены тесты на регрессию и concurrency/fault cases, если применимо;
- обновлены русскоязычные архитектурные/эксплуатационные документы и build/test log;
- заявленный статус готовности соответствует реальным результатам CI и acceptance.

## Обязательный результат для каждого PR

В PR должно быть заполнено:
1. Какие компоненты и контракты затронуты.
2. Какие ADR/разделы проверены.
3. Почему изменение не нарушает архитектуру.
4. Какие тесты подтверждают поведение и какие сценарии отказа проверены.
5. Какие документы обновлены.
6. Есть ли отклонение/временный legacy-механизм. Если да — ссылка на ADR, границы, риск, владелец и план удаления.
7. Что осталось не реализовано и какие проверки не запускались.

Пустые ответы «архитектура не затронута» допустимы только с кратким объяснением причины. Для чисто форматирующих или комментарийных изменений достаточно указать, что runtime/contract semantics не меняются, и подтвердить это diff.

## Блокирующие условия

PR не считается готовым к merge, если:
- архитектурная сверка не выполнена;
- обнаружено необоснованное противоречие ADR;
- изменение создаёт второго владельца recovery/commands/runtime;
- критический путь начинает зависеть от необязательного сервиса;
- несовместимость контракта не описана и не проверена;
- нет обязательных тестов или документации для заявленной функции;
- статус CI/acceptance представлен как успешный без фактического результата.

## Источник истины и порядок разрешения конфликтов

1. Действующие принятые ADR и утверждённые контракты.
2. Реализация, прошедшая acceptance и соответствующая ADR.
3. Текущий код без подтверждённого acceptance — не основание отменять архитектурное требование.
4. При конфликте двух ADR или отсутствии решения — зарегистрировать конфликт и разрешить его отдельным архитектурным решением до реализации спорной части.

Базовые обязательные документы: `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`, `docs/architecture/ADR_HTML5_RUST_PYTHON_RETIREMENT_RU.md` и применимые профильные ADR. Python не является целевой частью платформы; новые Python-компоненты, endpoints, subprocess launchers и fallback запрещены.

**Принцип:** каждое изменение AVIC проходит архитектурную сверку до и после реализации. Ни одна новая функция не должна незаметно уводить проект от согласованной архитектуры.

## Дополнительный обязательный gate: Command Engine и публикация

Для изменений, затрагивающих команды, точки, FBD, драйверы, deployment, alarms или межстанционное управление, сверять также разделы 5 и 14 ADR:
- все источники проходят единый Rust Command Ownership; прямые обходы запрещены;
- проверка Authority/Lease, arbitration/fencing, generation/quality/interlock выполняется в установленном порядке;
- Release/R​​elinquish адресный и вызывает повторный арбитраж;
- команды имеют correlation/idempotency, generation и корректный локальный deadline/межстанционный TTL;
- coalescing применяется только к безопасным идемпотентным операциям;
- ACK не считается физическим подтверждением; Readback поступает через Point/Signal Runtime;
- Audit durability/failure policy определена, SAFE не блокируется файловым/сетевым сервисом;
- Alarm Journal, Historian и Command/Audit очереди имеют разные гарантии доставки;
- Deployment координирует единый Release ID / Artifact ID / Generation: все участники Stage/Validate до Commit; partial activation имеет journal/recovery/fencing.

## Исполняемый контроль в CI

.github/workflows/architecture-gate.yml проверяет наличие заполненных архитектурных секций и отмеченных обязательных пунктов в теле каждого PR. Этот CI check должен быть настроен как required status check в branch protection для main. Сам workflow не может заменить настройку branch protection на стороне GitHub. Любое исключение — только отдельное ADR с ограниченной областью и сроком.


## Обязательный gate HTML5 / Rust / C и удаления Python

Для каждого изменения проверить:
- HTML/CSS/JavaScript остаётся клиентским Workbench и обращается к данным/командам только через Rust HTTP/Engineering API.
- Rust владеет canonical engineering model, project store/compiler, Driver Registry, deployment coordination, Supervisor и Station Runtime в пределах закреплённого ownership.
- C Workers выполняют только protocol I/O; их lifecycle принадлежит Rust Supervisor, а горячий data/command path не проксируется Supervisor.
- Не добавлены Python backend, runtime, UI server, driver host, compiler, subprocess launcher или fallback.
- Legacy Python, если затронут, явно помечен, имеет owner/plan удаления и не расширяет production behavior.
- Удаление legacy подтверждено dependency/package/runtime-path search и регрессионными тестами; отсутствие файла само по себе не доказывает отсутствие зависимости.
- Новый драйвер использует versioned Driver SDK manifest/capabilities/IPC и не требует протокольных ветвлений в общем Workbench/Core.


## Обязательный gate модульных библиотек

Для добавления/изменения SVG, FBD-блока, UI extension, widget, page template, driver package или другого ресурса проверить:
- ресурс имеет стабильный namespaced ID, версию, manifest/schema, зависимости и compatibility range;
- установка/обновление/отключение одного ресурса не меняет несвязанные ресурсы и проекты;
- зависимости закреплены по версиям/digest; обновление не меняет активный проект молча;
- подпись/доверие, hash, permissions, sandbox и ограничения ресурсов проверены;
- SVG sanitization запрещает script/event handlers/external fetch/опасные URL;
- FBD descriptor не считается доказательством наличия исполняемого Rust runtime; compiler/runtime compatibility проверена;
- breaking changes требуют явной migration preview, backup, approval и rollback;
- отсутствующий/несовместимый ресурс вызывает диагностируемое состояние, а не повреждение всего Workbench/Station;
- conformance tests подтверждают независимость установки/обновления и отсутствие регрессий в несвязанных модулях.

## Обязательный gate пользователей и опубликованных страниц

Для изменений identity, roles, permissions, sessions, pages или publication проверить:
- Rust HTTP Host выполняет authentication и authorization на каждом защищённом API/route; UI visibility не является enforcement;
- права scoped и разделяют view/edit/publish/operate/admin; read не подразумевает command;
- published revision immutable; draft edits не меняют опубликованную страницу до republish;
- публикация раскрывает только явно выбранную страницу, bindings и зависимости; не раскрывает engineering tree, driver config, FBD source или secrets;
- public access включается явно и не зависит от секретности URL; public page не получает Workbench session;
- read-only является default; command bindings explicit и проходят только через Rust Command Engine;
- session expiry/revocation, CSRF, secure cookies, CSP, XSS protection, rate limits, cache isolation и audit проверены;
- identity/policy failure fail-closed для защищённых данных и команд;
- access matrix проверена для anonymous, authenticated, group/role, private, revoked и expired sessions.


## Обязательный gate совместимости JACE-like Edge

Для любого изменения Core, FBD, драйвера, resource package, security, publication или deployment:
- проверено, что Workbench/PC/cloud не становится обязательной runtime dependency;
- локальная Station продолжает безопасную работу при потере связи с PC Supervisor;
- указаны target profiles, OS/CPU/ABI и resource budgets (CPU/RAM/flash/storage/network);
- Station Artifact проверен по capabilities до stage/activate; нет silent fallback или silent feature degradation;
- FBD editor descriptor отделён от реально доступной Rust execution implementation;
- SVG/HTML assets не являются зависимостью control runtime; в Edge поставляются только необходимые assets;
- C Worker имеет binary/ABI для целевого triple, корректный bounded IPC transport и локальный Supervisor lifecycle;
- serial BACnet MS/TP и Modbus RTU проверены на реальном target hardware и timing;
- проверены local command ownership, lease expiry, epoch/generation fencing, split-brain prevention, interlocks и physical readback;
- проверены network partition, worker crash/restart, power loss, storage exhaustion, rollback и flash-wear policy;
- Edge support не объявляется без hardware-in-loop evidence на квалифицированном устройстве.
