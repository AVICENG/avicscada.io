# ADR: Модульные библиотеки ресурсов AVIC

- Статус: PROPOSED — архитектурное решение; реализация и acceptance выполняются отдельными PR.
- Область: HTML5 Workbench, Rust Engineering Core, Project/Station Store, FBD, Graphics, resource packaging, deployment.
- Связанные решения: ADR_HTML5_RUST_PYTHON_RETIREMENT_RU.md, ADR_UNIVERSAL_DRIVER_SDK_RU.md, ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md.

## 1. Цель и инвариант

AVIC строится как расширяемая платформа. Добавление, обновление или удаление отдельного ресурса библиотеки не должно требовать перестройки всего приложения, изменения несвязанных редакторов или переписывания Station Runtime.

Это правило одинаково для:
- SVG и графических символов/шаблонов мнемосхем;
- FBD-блоков, функций, типов и библиотек блоков;
- UI-компонентов, виджетов, редакторов и инспекторов;
- шаблонов страниц, отчетов, alarm views и dashboard components;
- драйверных пакетов и schema/UI extensions;
- будущих типов инженерных ресурсов.

Общее ядро предоставляет стабильные versioned extension contracts. Конкретные ресурсы поставляются независимо и подключаются через каталог/Registry. Не допускаются скрытые зависимости, при которых установка одного ресурса меняет поведение несвязанных проектов.

## 2. Типы пакетов и Registry

Каждый ресурс имеет package manifest:
- стабильный namespaced resource_id;
- resource_kind и manifest_schema_version;
- package_version (SemVer), минимальные/максимальные совместимые версии AVIC contracts;
- publisher/author identity, подпись или доверенный источник, content digest;
- список файлов и entrypoints;
- dependencies с диапазонами версий и optional/required признаком;
- declared permissions/capabilities;
- schema/configuration metadata;
- migration hooks только через утверждённые декларативные миграции;
- license/attribution metadata, если применимо.

Rust Resource Registry отвечает за проверку manifest, доверия, целостности, совместимости, зависимостей, конфликтов ID и разрешений. Registry не исполняет произвольный код пакета с привилегиями Core. Пакет не может сам расширить свои права.

Каталог различает installed, enabled, disabled, incompatible, untrusted и update-available. Ошибочный/несовместимый пакет изолируется и не должен ломать загрузку других ресурсов или открытие проекта, который на него не ссылается.

## 3. SVG и Graphics Library

SVG — версионируемый ресурс с метаданными и контрактом отображения:
- уникальный ID, имя, категории, теги, версия, авторство;
- intrinsic size/viewBox, preview, локализуемое описание;
- типизированные declared bindings/ports и их direction;
- разрешённые состояния/анимации и mapping на канонические Point/Quality values;
- минимальная версия Graphics contract и список зависимостей.

SVG не получает произвольный доступ к DOM, сети, cookies, local storage, HTTP API или секретам. Перед использованием выполняются sanitization и allowlist-проверки: запрещаются script, event handlers, внешние ресурсы, опасные URL и неразрешённые embedded objects. Рендеринг выполняется из доверенного sanitized representation. Анимация не должна блокировать UI или влиять на runtime.

Добавление SVG расширяет библиотеку и поиск символов; оно не меняет общий Graphics Editor, canonical Point model или Runtime. Binding к точкам создаётся явным действием инженера и проверяется типами, направлением, Quality и правами.

## 4. FBD Block Library

Каждый FBD-блок объявляет:
- стабильный block_type_id и версию;
- типизированные входы/выходы, units, enum domains и nullable/quality semantics;
- параметры и schema их валидации;
- execution semantics, determinism, statefulness и reset behavior;
- scheduling/cost limits и ограничения target profiles;
- compiler/runtime contract version;
- визуальное представление для HTML FBD editor;
- migration policy для сохранённых экземпляров.

FBD Editor отображает блок по descriptor/schema, а не по набору protocol-specific или block-specific ветвлений. Rust Compiler валидирует типы, связи, параметры и совместимость до формирования Station Artifact. Runtime исполняет только блоки, для которых существует реализованный и проверенный Rust execution implementation, включённый в разрешённый target profile. Наличие descriptor или картинки блока не означает наличие runtime.

Новый блок добавляется отдельным пакетом и реализацией по стабильному Block ABI/IR contract. Если он использует новую общую семантику, сначала версионируется Core contract; нельзя маскировать несовместимое изменение под обычное добавление библиотеки.

Сохранённые проекты закрепляют block_type_id и совместимую версию/contract. Удаление или обновление блока не должно молча менять существующие экземпляры. Нужны explicit migration preview, diff, backup и approval; при отсутствии миграции проект остаётся открываемым в безопасном read-only/degraded режиме с понятной диагностикой.

## 5. Независимость, зависимости и жизненный цикл

- Ресурсы идентифицируются неизменяемым ID; display name не является ключом.
- Версии и content digests закрепляются в Project/Station dependency lock.
- Обновление библиотеки не обновляет автоматически закреплённые версии активных проектов.
- Изменения проходят validate → stage → activate; для неудачной активации предусмотрен rollback к Last-Known-Good.
- Удаление запрещено, пока ресурс используется, либо требует отдельного подтверждённого migration/removal plan.
- Соседние пакеты изолированы по namespace, permissions и dependency graph.
- Циклические зависимости отклоняются.
- API Registry стабильны, typed и версионированы; Workbench получает catalog descriptors через Rust API.
- Кэширование/preview не становятся источником истины; канонические метаданные принадлежат Rust Store/Registry.

## 6. Безопасность и эксплуатация

Пакеты проверяются до установки: signature/trust, hash, manifest schema, path traversal, size limits, dependency resolution и permissions. Пакеты не могут поставлять произвольные серверные Rust/C binaries как обычные SVG/FBD/UI resources. Исполняемые расширения — отдельная категория с отдельной политикой подписи, изоляции, ABI, платформенной совместимости и lifecycle.

UI extensions работают в ограниченном sandboxed context и используют только выданные typed capabilities. Запрещён прямой доступ к Worker IPC, Command Engine, SecretStore и внутренним runtime структурам.

## 7. Проверки conformance

Обязательны:
- install/enable/disable/uninstall одного пакета без изменения несвязанных ресурсов;
- manifest/schema/signature/hash/dependency validation;
- duplicate IDs, version conflicts, cycles, missing dependencies;
- corrupt/untrusted/incompatible package isolation;
- SVG sanitization, hostile payload rejection, no external fetch/script execution;
- typed SVG bindings, point quality/state updates and RBAC;
- FBD descriptor/IR/compiler/runtime compatibility and determinism;
- unsupported block is rejected before deployment, never silently substituted;
- project lockfile reproducibility and pinned-version behavior;
- update/rollback, migration preview, backup and no silent project mutation;
- Windows/Linux packaging and clean install/update/uninstall;
- UI responsiveness and bounded resource consumption.

## 8. Статус

SPECIFIED: требования этого ADR.
IMPLEMENTED / TESTED / ACCEPTED: не заявляются этим документом. Resource Registry, package manager, SVG sanitizer, FBD Block ABI, schema-driven editors, migration engine и conformance tests должны быть реализованы и проверены отдельными изменениями. Добавление ресурса нельзя считать модульным, пока проверка не докажет отсутствие регрессии в несвязанных модулях.
