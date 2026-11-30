# DEV343 — AVIC Station Manifest & Host Capabilities

Дата: 2026-11-30  
Статус: архитектурная спецификация перед реализацией. Не является реализованным runtime-контрактом.

## 1. Цель

Определить переносимый, версионируемый контракт, который описывает:
- что входит в AVIC Station application;
- какие runtime-компоненты и зависимости требуются;
- на каком профиле Host приложение может исполняться;
- какие capabilities обязан подтвердить целевой Host;
- почему deployment допускается, отклоняется или требует инженерного решения.

Manifest является основой одной инженерной модели для Server Station и Controller Station. Он не должен содержать секреты, реальные сетевые адреса площадки или локальную идентичность Host.

## 2. Что уже существует и почему нельзя смешивать

Аудит main подтвердил:
- `domain.models.Station` сейчас содержит `project_id` и `config_revision`; это доменная сущность, не полноценное описание исполняемого приложения.
- `RuntimeManager` хранит lifecycle state/generation и вызывает hooks; он не является Station Runtime и не проверяет runtime compatibility.
- `StationTransferManager` использует `AVIC_STATION_PACKAGE`, `FORMAT_VERSION = 1`, `avic-station.json` и `payload/station.json`. Его назначение — перенос инженерной конфигурации с исключением runtime history/secrets; импорт не активирует Station.
- `StationRuntimeView` в Public API — проекция состояния текущего RuntimeManager, а не Manifest.

Следовательно, DEV343 не переиспользует существующий transfer manifest как runtime contract и не меняет его семантику. Station Transfer Package и Station Deployment Package должны быть связаны, но иметь разные схемы и жизненный цикл.

## 3. Термины

| Термин | Значение |
|---|---|
| Station Definition | Инженерная модель приложения: компоненты, свойства, связи, точки, графика, alarms, schedules и bindings |
| Station Manifest | Машиночитаемое описание состава, требований и совместимости Station |
| Deployment Package | Подписанный неизменяемый артефакт: Manifest + payload + hashes + signature metadata |
| Host | Сервер, промышленный PC или AVIC Controller, на котором запускается Runtime |
| Host Capabilities | Подписанный/доверенный снимок возможностей конкретного Host, предоставляемый Runtime Host |
| Runtime ABI | Контракт совместимости между Manifest/IR и исполняющим движком |
| Target Profile | Server, Controller или иной явно поддерживаемый профиль |
| Compatibility Report | Проверяемый результат сопоставления Manifest и Host Capabilities |

## 4. Разделение пакетов

### 4.1. Engineering Transfer Package

Существующий `AVIC_STATION_PACKAGE v1` остаётся форматом экспорта/импорта инженерных данных. Он не является исполняемым артефактом и не даёт права запускать приложение.

### 4.2. Deployment Package

Новый deployment package создаётся отдельным этапом из проверенной Station Definition и включает:
- `manifest.json` — Station Manifest;
- `payload/` — канонический IR, component configuration, point bindings, graphics/resources и только разрешённые runtime assets;
- `integrity/` — hashes каждого payload entry и canonical package digest;
- `signature/` — подпись издателя/инсталляции и идентификатор ключа/сертификата без приватного ключа.

Пакет immutable после подписания. Любое изменение payload требует нового digest и новой подписи. Подпись проверяется до распаковки/активации; архивные пути, symlink, traversal, дублирующиеся имена и превышение лимитов отклоняются.

## 5. Manifest schema — обязательные верхнеуровневые поля

Предлагаемое пространство имён: `avic.station.manifest`.  
Первая версия схемы: `schema_version = "1.0"`.

| Раздел | Обязательные поля | Назначение |
|---|---|---|
| schema | namespace, schema_version | Версия самого формата |
| identity | station_id, station_name, application_id, application_version | Стабильная идентичность и версия приложения |
| source | project_id, source_revision, created_by_tool, created_at_utc | Происхождение сборки |
| runtime | runtime_family, runtime_abi, ir_format, ir_version, execution_model | Требуемый исполнительный контракт |
| target | allowed_profiles, required_architectures, required_os_families | Допустимые цели |
| components | component_id, type_id, type_version, config_ref | Состав Station |
| dependencies | package_id, version_range, digest, publisher | Зависимости и их точная идентичность |
| drivers | driver_id, package_id, version_range, required_capabilities | Требуемые драйверы и функции |
| points | point_id, type, unit, direction, binding_ref, owner_policy | Типы и связи точек; не фактические runtime values |
| execution | tasks, period/budget, priority, deadline_policy, resource_budget | Требования к циклам и вычислительным ресурсам |
| security | required_security_profile, command_policy_ref, trust_requirements | Минимальные требования безопасности |
| resources | memory_min, storage_min, cpu_budget, queue_limits | Ресурсные пределы |
| compatibility | minimum_runtime_version, maximum_tested_runtime, compatibility_policy | Правила совместимости |
| payload | entries, hashes, total_size | Состав и целостность payload |

Все поля имеют строгие типы, ограничения размера, допустимые enum и правила неизвестных полей. Для каждой версии схемы публикуется JSON Schema и каноническое представление для подписания. Парсер отклоняет неизвестную major version; неизвестные поля не должны молча игнорироваться в security-critical разделах.

## 6. Host Capabilities contract

Host публикует только фактически обнаруженные/проверенные capabilities, а не обещания продукта. Минимальные группы:

1. Identity/runtime: Host ID (в локальном доверенном контексте), Runtime version, ABI, IR versions, build hash, enabled features.
2. Platform: OS family/version, CPU architecture, endianness, supported instruction baseline, target profile.
3. Resources: available/allocatable RAM, storage, CPU budget, thread/task limits, queue capacity.
4. Execution: supported block type/version set, task scheduling modes, minimum/maximum supported cycle, timer resolution, state persistence capability.
5. I/O: available local interfaces, supported I/O backends, channel count/types, isolation and watchdog features.
6. Drivers: trusted package IDs/versions, protocol and transport capabilities, driver resource limits.
7. Security: signature algorithms, trust roots, secure storage, process isolation, local IPC peer authentication, command authorization/fencing.
8. Recovery: watchdog, startup recovery, durable state, atomic activation/rollback capability, power-loss behavior profile.
9. Networking: supported Station Protocol versions/transports and security suites.

Host Capabilities не содержит секреты, private keys, пароли, device credentials или незащищённые полевые адреса. Динамические ресурсы и состояния отделяются от статических hardware/runtime capabilities.

## 7. Compatibility evaluation

Validator выдаёт один из результатов:
- `COMPATIBLE` — все обязательные требования доказуемо удовлетворены;
- `COMPATIBLE_WITH_WARNINGS` — только необязательные возможности отсутствуют, а Manifest явно разрешает такое ограничение;
- `INCOMPATIBLE` — не хватает обязательной capability, ABI/IR несовместим, ресурсный бюджет не соблюдается или нарушено требование безопасности;
- `UNVERIFIED` — Host не предоставил достоверные данные или trust chain не подтверждён.

Нельзя автоматически понижать требования, подменять драйвер, менять период цикла, исключать блоки или переходить к Python execution. Любое допустимое ограничение должно быть явно описано в Manifest и отражено в подписанном Compatibility Report.

Compatibility Report фиксирует:
- manifest digest и Host capability snapshot ID;
- Runtime/ABI/IR versions;
- каждое проверенное требование и evidence;
- warnings/blockers;
- validator version;
- решение и время UTC.

Изменение Host capabilities после проверки инвалидирует прежний report для новой активации.

## 8. Execution model и ресурсы

Manifest описывает логические execution tasks, а не OS threads. Для каждой задачи задаются:
- стабильный task ID;
- период или event-trigger mode;
- priority class;
- deadline;
- допустимый execution budget;
- input snapshot policy;
- overrun policy;
- startup/restart state policy.

Фактическое расписание принадлежит Rust Station Runtime. Manifest не задаёт произвольные shell commands, process paths, DLL/SO loading paths или callbacks. Цикл не может делать блокирующие network calls.

Resource budget проверяется на target до activation. Если бюджет превышен, deployment блокируется; автоматическое изменение периода/приоритета запрещено без новой инженерной ревизии и повторной подписи.

## 9. Point ownership и driver bindings

Manifest описывает определения и bindings, но не становится владельцем runtime values:
- Point Definition задаёт тип, unit, direction и стабильный ID.
- Driver Binding ссылается на требуемый driver capability и protocol endpoint reference.
- Endpoint credentials и площадочные адреса разрешаются локально через protected site binding/SecretStore, не включаются в общий пакет.
- Execution Owner и Command Authority задаются декларативной политикой и проверяются Runtime.
- Один физический output имеет только одного активного writer owner; второй независимый owner недопустим.
- Driver acquisition передаёт нормализованный ingress в Rust Station Point/Signal Runtime; Python не является конечным владельцем production value/quality.

## 10. Station lifecycle и deployment handshake

Manifest validation является только подготовкой, а не активацией. Целевой процесс:
1. Build — собрать canonical IR и deployment payload.
2. Validate — schema, graph, dependencies, security, point bindings, resource/timing budgets.
3. Sign — подписать immutable package.
4. Transfer — доставить пакет на выбранный Host.
5. Verify — проверить подпись, digest, anti-rollback policy и target identity.
6. Prepare — разместить пакет в staging slot, проверить runtime/driver/capabilities и подготовить восстановление.
7. Activate — атомарно переключить active revision с generation/fencing.
8. Acknowledge — подтвердить активную ревизию и runtime health.
9. Rollback — восстановить последнюю подтверждённую ревизию при ошибке активации/health gate.

До отдельной реализации этих этапов существующий Station Transfer Import остаётся `NOT_ACTIVATED`. Не заявлять, что текущий RuntimeManager или StationTransferManager уже выполняет этот handshake.

## 11. Безопасность

- Manifest и payload считаются недоверенными до проверки подписи, схемы и целостности.
- Никаких секретов, private keys, site credentials или произвольных endpoint credentials в deployment package.
- Только allowlisted component/driver package IDs и подписанные версии.
- Неизвестный component type или driver capability блокирует активацию.
- Запрещены произвольный код, скрипты и динамическая загрузка неподписанных библиотек.
- Anti-rollback policy проверяет допустимую ревизию и generation.
- Compatibility и activation решения аудируются.

## 12. Порядок реализации

1. DEV343: согласовать Manifest/Capabilities schema, enums, compatibility outcomes и versioning.
2. DEV344: формализовать FBD semantic contract и block catalog; Manifest должен ссылаться на него, а не дублировать semantics.
3. DEV345: канонический IR и validator; определить точную связь IR digest с Manifest.
4. DEV346: Rust Station Runtime, который принимает только проверенные IR/Manifest и предоставляет capabilities.
5. Следующие этапы: signed deployment, server profile, controller profile и Station Protocol.

## 13. Блокирующие решения перед кодом

Следующие значения нельзя придумывать или закреплять без технической проверки:
- окончательные JSON Schema поля/regex/лимиты и canonical JSON algorithm;
- конкретные Runtime ABI и IR version strings;
- минимальные cycle periods и CPU/RAM budgets для каждого supported target;
- trust root/key rotation и anti-rollback storage;
- окончательный список block IDs/versions и driver capability IDs;
- точные Host Capabilities evidence sources на Windows/Linux/embedded.

DEV343 задаёт архитектурный контракт и явные неизвестные. Реализация должна добавить schema fixtures, negative tests, signature tests, compatibility matrix и migration tests для существующего Station Transfer v1.

## 14. Acceptance criteria

- Transfer Package v1 и Deployment Package не смешаны.
- Manifest versioned, canonical, signed and immutable.
- Host capabilities основаны на проверяемых данных.
- Compatibility result воспроизводим и объясним.
- Неизвестные/недоверенные зависимости fail closed.
- Нет секретов и site-specific credentials в package.
- Неподдерживаемые targets, blocks, drivers и resource budgets блокируют activation.
- Один authoritative owner для production point values/quality и физических выходов.
- Python не является production execution fallback.
- Server/Controller profiles используют один IR/runtime ABI с capability validation.
- Все решения отражены в русской документации и тестовых векторах.

**Статус:** спецификация DEV343. Код и тесты не изменялись.


## 14. Связь с FBD Component Extension Platform (DEV344)

Manifest не должен дублировать семантику блоков или ссылаться только на короткое имя типа. Каждый используемый компонент обязан быть разрешён через Component Type Registry и зафиксирован в сборке следующими данными:
- type_id, type_version;
- descriptor_digest, semantic_contract_version, semantic_digest;
- package_id, package_version, package_digest, publisher_id;
- требуемые execution_abi, backend и target capabilities;
- state schema version и ресурсные требования, если компонент stateful.

Dependency closure фиксируется в Deployment Package/lockfile. Host Capabilities подтверждает фактическую поддержку точного пакета/ABI/backend и ресурсов. Отсутствие любой обязательной зависимости блокирует deployment fail-closed. Удаление пакета из Palette не снимает references существующих project/deployment/rollback revisions.

См. AVIC_FBD_COMPONENT_EXTENSION_ARCHITECTURE_DEV344_RU.md. Эта ссылка уточняет Manifest DEV343; она не означает, что Component Registry или package loader уже реализованы.
