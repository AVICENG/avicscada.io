# Архитектурное решение: AVIC System Project, приложения и повторное использование инженерных решений

**Статус:** PROPOSED — решение подготовлено для архитектурного review; до реализации требует сверки с существующими Rust contracts и acceptance gates.  
**Дата:** 2026-12-05  
**Область:** Engineering Workbench, Rust Engineering Core, Rust Station Runtime, Rust Supervisor, Deployment Manager, C Protocol Workers.

## 1. Цель и главный принцип

AVIC должна позволять инженеру самостоятельно создавать технологические алгоритмы, сохранять их как собственные шаблоны и повторно применять на других установках. Система не должна навязывать единственную типовую логику AHU, насосной группы или другого оборудования: одинаковое оборудование у разных инженеров может иметь разные алгоритмы, последовательности, блокировки и правила управления.

**Главный UX-принцип:** инженер работает с оборудованием, точками и FBD-блоками через визуальные операции; AVIC автоматически выполняет проверку типов, сопоставление интерфейсов, управление идентификаторами, компиляцию и подготовку загрузки. Сложность внутренних контрактов не должна перекладываться на инженера, но опасные решения нельзя принимать молча.

Архитектурная цель — объединить:
- единое инженерное пространство объекта;
- независимые исполняемые приложения SCADA и контроллеров;
- единый FBD editor и единый Rust engineering/compiler/runtime contract;
- автономность каждого контроллера;
- повторное использование пользовательских инженерных решений;
- независимую и защищённую загрузку приложений.

## 2. Основное решение: один System Project, много независимых Applications

Не создавать отдельные несовместимые продукты или форматы «SCADA FBD» и «Controller FBD». Не помещать все исполняемые алгоритмы объекта в одну общую программу.

Вводится иерархия:

`System Project → Applications → FBD Graphs / Pages → Execution Artifacts`

### 2.1 System Project

System Project — единая инженерная модель объекта. Он содержит:
- структуру объекта, площадок, систем и оборудования;
- сеть, устройства, протоколы и обнаруженные точки;
- канонические Point/Signal identities и metadata;
- SCADA Application;
- отдельные Controller Applications;
- типизированные Interface Contracts между приложениями;
- библиотеки, шаблоны и версии зависимостей;
- deployment topology, целевые платформы и историю изменений.

System Project — инженерная область согласованности, а не один исполняемый runtime. Он не означает, что все программы должны загружаться одновременно или исполняться в одном процессе.

### 2.2 Applications

Каждое Application — самостоятельная единица компиляции, исполнения, версии, проверки и deployment.

Обязательные типы:
- **SCADA Application** — верхнеуровневая диспетчерская логика, агрегация, вычисления объекта, межпротокольные сценарии, supervisory commands, связи с мнемосхемами/архивами/тревогами.
- **Controller Application** — отдельная программа конкретного целевого контроллера: локальные I/O, регуляторы, последовательности, блокировки и локальные защиты.

В System Project может быть одно или несколько SCADA Applications, если это потребуется для масштабирования, и любое число Controller Applications. По умолчанию каждому физическому/логическому контроллеру соответствует отдельное Controller Application с явным Target Controller ID.

Controller Application принадлежит целевому контроллеру и должно автономно исполняться на нём без зависимости от SCADA, браузера, Workbench, Python, AI или cloud. Потеря связи с SCADA не должна останавливать локальные циклы и защиты.

### 2.3 Единый редактор

SCADA и Controller Applications редактируются одним FBD Editor и используют одну каноническую модель графа, один типовой контракт блоков и один Rust Compiler. Различия задаются выбранным Application Target и его capability profile, а не разными языками или несовместимыми редакторами.

UI обязан явно показывать активное Application и целевой контроллер. Перетаскивание точки или блока в неверное Application должно вызывать понятное предупреждение/предложение создать корректный интерфейсный сигнал, а не создавать скрытую межпроцессную связь.

## 3. Границы исполнения и протокольная интеграция

### 3.1 Разделение уровней

- SCADA Application компилируется в артефакт SCADA Runtime.
- Каждое Controller Application компилируется в отдельный артефакт целевого Rust Station Runtime.
- Rust Supervisor остаётся единственным владельцем жизненного цикла C Protocol Workers.
- C Workers выполняют реальный protocol I/O; FBD-блоки не открывают сокеты, не запускают процессы и не реализуют второй драйверный стек.
- Station Runtime исполняет FBD и владеет Point/Signal Runtime и Command Engine.

### 3.2 FBD как протокольный шлюз

FBD может соединять сигналы разных протоколов и выполнять роль логического/типизированного шлюза, например:

`BACnet Input → Scale/Filter → FBD Logic → Modbus Output`

Это допустимо только если:
- обе точки объявлены и доступны в модели;
- типы, единицы, диапазоны и направления совместимы;
- приложение имеет право использовать обе точки;
- для межконтроллерной связи существует явный Interface Contract;
- запись проходит через единый Command Engine: LEASE → ARB → VALID;
- качество, freshness, generation, interlocks и результат команды сохраняются;
- ACK/NACK протокола не подменяет физический readback.

Protocol Adapter blocks — типизированные представления I/O/команд/статусов и bindings, а не альтернативные C Workers. Неподдерживаемые protocol operations и target capabilities отклоняются fail-closed.

### 3.3 SCADA и Controller — разные полномочия

SCADA может запросить изменение задания или команду, но не получает автоматического права напрямую владеть физическим выходом контроллера. Локальный Controller Application сохраняет конечную проверку допустимости, межблокировок, локального режима/приоритета и безопасного состояния.

Физическая точка имеет одного определённого владельца записи. Несколько источников команд разрешаются только через явный arbitration/priority policy, а не через несколько независимых FBD writers.

## 4. Межпроектные Interface Contracts

Связь между Applications не является произвольной ссылкой на блок или страницу. Она представляется типизированным, версионируемым контрактом.

Каждый интерфейсный сигнал/порт включает:
- Stable Interface ID и стабильный Point/Signal ID;
- имя и описание для инженера;
- направление Producer → Consumer;
- тип, единицы измерения, допустимый диапазон;
- Quality/freshness semantics;
- owner/authority и write policy;
- обновление/период/событийную семантику;
- версию и совместимость контракта;
- поведение при потере связи, stale data и восстановлении;
- требования к security scope и audit.

Контракт публикуется producer Application и импортируется consumer Application через явную dependency. Переименование label не меняет ID. Изменение типа, единиц, направления, authority или fail-state создаёт новую несовместимую либо явно мигрируемую версию контракта.

Изменение контракта автоматически выявляет все зависимые Applications. AVIC показывает инженеру понятный список затронутых программ и предлагает совместное обновление/миграцию. Не допускается тихое изменение интерфейса или автоматическая активация несовместимых поколений.

## 5. Пользовательские инженерные шаблоны — основная функция

### 5.1 Инженер создаёт собственное решение

Инженер начинает с пустого FBD, с точек из дерева, с ранее созданного фрагмента или с собственного оборудования. Он сам определяет:
- функциональные страницы и группы;
- состав и расположение блоков;
- внутренние и межстраничные связи;
- параметры и последовательности;
- интерфейсные входы/выходы;
- execution/task requirements.

AVIC не предписывает типовую логику AHU/насоса и не меняет алгоритм без согласия инженера. Встроенные примеры могут быть учебными/опциональными, но не должны подменять пустой рабочий проект или объявляться готовым production solution.

### 5.2 Сохранение как Template

Любой корректный объём можно сохранить как reusable template:
- отдельный блок или функциональная группа;
- набор связанных блоков;
- одна или несколько FBD-страниц;
- полная функциональная единица оборудования;
- целое Controller Application как solution;
- при необходимости — SCADA subsystem template.

Template хранит не изображение схемы, а инженерные данные:
- выбранные страницы, блоки, порты и canonical edges;
- параметры и явные state schema/version;
- typed template interface ports;
- внешние зависимости и требуемые bindings;
- библиотечные зависимости и точные версии;
- execution/task requirements;
- целевые capabilities/ограничения;
- описание, категория, keywords, авторство/источник и revision.

Физические адреса, конкретные device instance IDs, секреты, credentials, текущие online values и deployment identity не копируются как переносимые значения. Они становятся внешними параметрами/привязками нового экземпляра.

### 5.3 Вставка/копирование

Операция **Copy / Create from Template** создаёт независимый экземпляр:
- новые Stable IDs для всех клонируемых объектов и внутренних связей;
- сохранение внутренней топологии и межстраничной семантики;
- атомарный remap всех внутренних references;
- внешние интерфейсы превращаются в список требуемых bindings;
- пользовательские физические адреса и секреты не переносятся;
- новая копия получает собственные Revision, Artifact lineage и deployment target.

Копия по умолчанию полностью независима от оригинала. Изменение исходного Application или шаблона не меняет ранее созданные экземпляры.

### 5.4 Сопоставление точек нового оборудования

После вставки шаблона AVIC открывает короткий Binding Assistant:
- показывает ожидаемые сигналы шаблона;
- предлагает совместимые реальные точки по типу, единицам, направлению, protocol capability и контексту оборудования;
- явно отмечает точные совпадения, неоднозначные варианты и отсутствующие точки;
- позволяет перетащить точку из дерева на интерфейсный порт;
- проверяет уникальность writer ownership и допустимость команды;
- требует подтверждения инженера для неоднозначных и командных привязок.

Совпадение только по имени недостаточно. Нельзя молча подключить похожую точку, изменить единицы, направление, адрес устройства или владельца записи. Неопределённые bindings остаются unresolved и блокируют Compile/Activate, если обязательны.

### 5.5 Обновление шаблона и независимость копий

Разделить три действия:
- **Copy** — создать независимый экземпляр.
- **Save as Template / Publish Revision** — сохранить новую версию шаблона.
- **Compare / Apply Selected Changes** — показать diff и вручную выбрать перенос изменений в существующий экземпляр.

Обновление шаблона никогда не переписывает экземпляры автоматически. Для применения изменений требуется preview, dependency/binding revalidation, ID-safe migration и подтверждение. Изменения логики/состояния могут требовать отдельной state migration и обслуживания.

## 6. Простота для инженера: сложность внутри, простые операции снаружи

Основные операции Workbench должны быть доступны напрямую:
- перетащить Point из дерева на страницу;
- перетащить блок из библиотеки;
- соединить порты, переместить блок — связи сохраняются;
- выбрать Application/Controller из понятного списка;
- сохранить собственную схему как Template;
- создать копию и сопоставить точки;
- нажать Check/Compile;
- увидеть конкретные ошибки на соответствующих точках/блоках;
- загрузить только выбранное Application.

Не заставлять инженера вручную создавать UUID, редактировать JSON manifests, назначать Generation, писать сетевые адреса в FBD-блоки или разбираться с IPC.

Автоматизация UI:
- автопрокладка и перестройка линий;
- поиск и предложение совместимых портов;
- предложение конвертеров единиц/типов только с явным preview/acceptance;
- автоматическая группировка и функциональная навигация;
- cross-reference и переход к источнику/потребителям;
- сохранение пользовательских библиотек и шаблонов;
- undo/redo и транзакционные операции;
- diagnostics, объясняющие проблему и путь исправления.

Визуальная простота не отменяет инженерную прозрачность: пользователь должен видеть, к какой точке, контроллеру, контракту и владельцу относится каждый сигнал.

## 7. Защита от коллизий и конкурентных изменений

Ввести раздельные revision domains:
- System Project Revision;
- Application Revision;
- Template Revision;
- Interface Contract Revision;
- Point/Binding Revision;
- Artifact ID + Generation;
- Deployment/Target revision.

Каждая запись/изменение содержит expected revision (optimistic concurrency). Если другой инженер изменил тот же объект, операция не перезаписывает его молча: показывается конфликт с diff и вариантами разрешения.

Правила:
- Stable IDs являются identity; labels, номера, адреса и координаты — metadata.
- Два Applications не могут независимо объявить себя владельцем одной физической output point.
- Изменение одного Application не переписывает другой Application.
- Общие контракты и библиотечные зависимости имеют версии и совместимость.
- Сборка фиксирует exact dependency revisions; повторная сборка не должна незаметно подхватить более новую библиотеку.
- Изменение целевого устройства, I/O mapping или authority требует повторной валидации.
- Конфликты обнаруживаются до deployment, а не после запуска.

## 8. Компиляция и Deployment

Engineering Model, Execution Artifact и Deployment State — три разные сущности.

### 8.1 Compile

Rust Compiler компилирует только выбранное Application и полный набор зафиксированных зависимостей. Проверяет:
- корректность FBD graph и всех ports/edges;
- unresolved/missing bindings;
- типы, единицы, диапазоны и quality semantics;
- point ownership, command authority и interlocks;
- interface contract compatibility;
- block/library version and target capability;
- scheduler/task/resource limits;
- state schema/migration;
- driver/worker dependencies и target identity.

Compile не меняет работающую программу. Ошибка блокирует создание deployable artifact.

### 8.2 Независимый deployment

SCADA Application и Controller Applications имеют независимые артефакты и циклы загрузки. Изменение SCADA не должно автоматически перезаписывать контроллеры; изменение одного Controller Application не должно загружаться в соседний контроллер.

Для каждого target:
1. Build signed Artifact с Artifact ID, Generation и exact dependency manifest.
2. Stage — передать подготовленный артефакт, не меняя active runtime.
3. Verify — проверить подпись, target identity, generation/epoch, контрактные зависимости, ресурсы, драйверы, bindings и readiness.
4. Activate — переключить целевой Runtime на согласованное поколение.
5. Confirm — подтвердить готовность и наблюдаемое состояние.
6. Rollback — восстановить Last-Known-Good только если его зависимости/состояние совместимы и восстановление безопасно; иначе перейти в явно определённое безопасное состояние и потребовать обслуживания.

Не допускать смешения страниц, графа, bindings, библиотек, interface contract и Worker manifest разных Generation.

### 8.3 Совместное обновление нескольких приложений

Если изменение контракта требует обновления нескольких приложений, Deployment Manager строит dependency plan:
- определить producer/consumer и несовместимые версии;
- подготовить все артефакты;
- проверить порядок/совместимость активации;
- применять staged rollout с backward-compatible contract, если это возможно;
- иначе выполнить согласованное окно обслуживания/координированную активацию.

Не обещать глобальную атомарность нескольких независимых контроллеров, если транспорт и runtime не обеспечивают такую гарантию. При частичном отказе система должна показать точное состояние каждого target и не объявлять объект согласованным.

## 9. Общая модель платформ и capabilities

Один FBD язык и compiler IR поддерживаются на Windows SCADA host и будущих Linux AVIC controllers. Разные targets могут иметь разные capabilities.

Каждый Application объявляет Target Profile:
- OS/CPU/runtime profile;
- поддерживаемые block types и library versions;
- protocol/Worker capabilities;
- доступные I/O и ресурсы;
- допустимые scan/task periods;
- memory/CPU ceilings;
- state persistence and recovery capabilities;
- security/trust capabilities.

Compile-time validation запрещает блоки/функции, недоступные на target. Не создавать отдельные несовместимые версии языка для SCADA и контроллеров. Общие блоки доступны везде, где их semantics и ресурсы поддерживаются; SCADA-only blocks не попадают в controller artifact.

## 10. Каноническое владение данными и мнемосхемы

Мнемосхемы, тренды, alarm views и UI bindings ссылаются на канонические Point/Signal IDs или опубликованные Application interface signals, а не на координаты блоков, номера страниц или временные имена.

Перемещение блока, страницы, копирование Template или изменение layout не должно ломать мнемосхему. Копирование установки создаёт новые identities и требует явного/предложенного remapping graphic bindings.

Point/Signal Runtime остаётся единым авторитетным владельцем значения, Quality, timestamp, sequence, freshness и generation context. FBD output не может напрямую обходить Command Engine.

## 11. Архитектурные запреты

- Не создавать один монолитный исполняемый FBD graph для всех контроллеров.
- Не создавать два несовместимых FBD языка/редактора для SCADA и controllers.
- Не делать SCADA обязательным runtime dependency для локального управления.
- Не копировать физические адреса, секреты, runtime identity и deployment generation в reusable templates.
- Не разрешать heuristic bindings по совпадению labels без подтверждения.
- Не разрешать несколько независимых writers для одной физической точки.
- Не активировать несовместимые interface contract generations.
- Не менять экземпляры при публикации новой template revision.
- Не считать drag/drop, наличие UI или успешный compile доказательством runtime/field acceptance.
- Не помещать FBD execution, point scheduler или protocol I/O в Python.
- Не помещать FBD logic в C Workers; C остаётся protocol I/O boundary.
- Не объявлять multi-controller atomic deployment без реальной распределённой гарантии.

## 12. Связь с ранее утверждёнными ADR и текущими компонентами

Это решение дополняет, а не отменяет:
- `FBD_EDITOR_PAGE_MODEL_ADR_RU.md` — страницы, canonical graph, edges, templates и editor UX;
- `PYTHON_RETIREMENT_POLICY_RU.md` — конечный стек Rust + C + HTML5/JavaScript;
- Station Artifact / Generation / signed deployment contracts;
- Rust Supervisor и Rust Station Runtime;
- Worker Control Plane / Data Plane separation;
- единую Point Ownership и Command Authority model.

Перед реализацией обязательна source-level сверка существующих схем/контрактов: Project/Station model, FBD graph/compiler, Point Registry, Station Artifact resolver, Worker manifests, Application/Target identity, Deployment Manager, Command Engine и UI tree. Этот ADR не утверждает, что эти механизмы уже реализованы.

## 13. Поэтапная реализация

1. **Model and contract first:** System Project, Application, Target Profile, Template, Interface Contract, revision domains и ownership schema в Rust; без UI-макета вместо реальной модели.
2. **Single editor / multiple Applications:** один editor, явный target selector, раздельные graph/revision scopes, пустой проект и базовые операции.
3. **Template lifecycle:** Save as Template, copy, stable-ID remap, external typed ports, binding assistant, diff/selected update.
4. **Cross-application signals:** producer/consumer contracts, point ownership, quality/freshness, command authority и совместимость версий.
5. **Compile validation:** target-aware compiler, dependency lock, graph/contract/ownership validation, reproducible artifact.
6. **Independent deployment:** per-target Stage/Verify/Activate, Generation/Epoch fencing, status reconciliation и safe rollback policy.
7. **Field acceptance:** Windows SCADA и Linux controller, positive protocol-to-runtime E2E, failure injection, reboot/recovery, mixed-version and concurrency tests, hardware/soak acceptance.

Каждый этап должен иметь SPECIFIED / IMPLEMENTED / TESTED / ACCEPTED статус с exact commit, CI run, platform и E2E evidence. До этих доказательств промышленная готовность не заявляется.

## 14. Критерии приёмки архитектуры

- Инженер может создать собственное FBD-решение без навязанной типовой логики.
- Любой разрешённый фрагмент/многстраничная схема/Application может быть сохранён как версионированный Template.
- Копия имеет новые Stable IDs, сохраняет внутренние связи и не зависит от исходника.
- External point bindings не копируют физические адреса и требуют разрешения/проверки.
- Один System Project содержит SCADA и несколько Controller Applications, но каждый Application имеет независимый graph, Artifact и deployment target.
- Изменение одного Application не изменяет другие.
- Межприложенческий обмен версионирован, типизирован и диагностируем.
- Конфликт writer ownership, stale revision, incompatible target или contract блокирует Compile/Activate.
- Один FBD editor/compiler/runtime semantics используются на всех поддерживаемых платформах.
- Controller Application автономен от SCADA.
- Загрузка одного контроллера не меняет соседние контроллеры.
- При контрактном обновлении выявляются все зависимые приложения и формируется согласованный deployment plan.
- Мнемосхемы и history bindings устойчивы к перемещению/копированию FBD страниц и блоков.

**Текущий статус:** SPECIFIED в этом ADR; IMPLEMENTED / TESTED / ACCEPTED — не заявляются. Реализация начинается только после сверки с текущими source contracts и разбиения на небольшие проверяемые изменения.
