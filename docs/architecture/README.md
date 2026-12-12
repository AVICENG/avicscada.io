# AVIC Architecture — нормативные решения

Этот каталог содержит архитектурные решения (ADR), обязательные для проектирования, реализации и проверки AVIC. Если реализация, тест или новый PR противоречит принятому ADR, противоречие должно быть явно устранено до принятия изменения.

## Неизменяемый целевой стек AVIC — обязательный постулат

**Rust + C + HTML5/JavaScript. Python в конечном продукте отсутствует.**

| Технология | Единственная нормативная роль |
|---|---|
| Rust | Engineering Core, versioned API, canonical model, FBD compiler, Station Artifact, Security/Audit/Deployment, Supervisor, Station Runtime, points/signals, scheduler и Command Gateway |
| C | Изолированные protocol I/O Workers; жизненным циклом владеет Rust Supervisor |
| HTML5 + JavaScript | Полный инженерный Workbench: UI, дерево, редакторы, FBD pages/blocks/wires, инспекторы, визуализация и диагностика через Rust API |
| Python | Только временный legacy/migration bridge и offline reference tests; не входит в целевой продукт, runtime, установщик или образ контроллера; новые Python-функции и зависимости запрещены |

**Запрещено:** Python как backend конечной системы, FBD/logic executor, point scheduler, protocol driver, process supervisor, authoritative store или fallback при отказе Rust. Удаление legacy Python проводится после миграции соответствующей функции и прохождения Windows/Linux regression + positive E2E; до этого Python явно маркируется временным и не получает новых функций.

Изменение этого стека возможно только отдельным ADR с явным пересмотром данного постулата. Каждый PR обязан сверять изменения с этим разделом и `ADR_RUST_ENGINEERING_CORE_AND_RUNTIME_RU.md`.

## Обязательные целевые принципы

### [Rust Engineering Core, Variant B, AI и Network Engineering Assistant](ADR_RUST_ENGINEERING_CORE_AND_RUNTIME_RU.md)

**Статус:** принято; обязательное архитектурное решение.

Ключевые положения:

- **Rust** — каноническое инженерное ядро, модель объектов и типов, FBD Compiler, Station Artifact, API, безопасность, аудит, deployment и единственный Station Runtime.
- **HTML5/JavaScript** — Workbench и графический инженерный интерфейс через аутентифицированные версионированные Rust API.
- **Python** — временный миграционный слой; не является обязательной зависимостью целевого продукта и не исполняет FBD, протоколы или runtime-функции.
- **C Workers** — изолированный протокольный I/O под единственным управлением Rust Supervisor.
- **Одна модель станции, один Station Artifact, один Point/Signal Runtime и один Command Gateway** для Windows SCADA и будущих Linux AVIC Controllers.
- **AI Assistant** — опциональный сервис через Rust AI Gateway; поддерживает облачные и локальные модели, не зависит от Python и не входит в детерминированный control scan.
- **AI Network Engineering Assistant** — помогает проектировать, обследовать и диагностировать сложные сети автоматизации: IP/subnet/VLAN, маршрутизацию, firewall/ACL, BACnet/IP BBMD/Foreign Device, Modbus TCP, шлюзы и сетевые связи контроллеров.
- Сетевой AI по умолчанию работает в режиме чтения и рекомендаций. Изменения требуют авторизованного подтверждения, плана проверки, оценки воздействия и восстановления/отката. Неизвестные данные не угадываются; выводы связываются с доказательствами. Секреты не передаются модели в открытом виде.
- Контроллеры должны работать автономно без Python, Workbench, AI и облачного соединения.


## Python retirement

### [Политика сокращения и вывода Python](PYTHON_RETIREMENT_POLICY_RU.md)

**Статус:** обязательная политика миграции. Запрещено развивать параллельные Python runtime/FBD реализации; удаление legacy кода выполняется после переключения consumers и подтверждения E2E Windows/Linux.

## Rust FBD Runtime implementation status

### [FBD Runtime — статус реализации DEV602–DEV615](../../AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/docs/architecture/FBD_RUNTIME_IMPLEMENTATION_STATUS_DEV610_RU.md)

**Статус:** реализован начальный Rust foundation (Boolean execution, DELAY, scheduler и Station Point binding); production acceptance не пройдена. Windows/Linux CI, signed Artifact activation и authenticated Worker ingress остаются обязательными gates.

## Runtime Worker provisioning gate

### [Production Worker Provisioning — DEV575 gap audit](PRODUCTION_WORKER_PROVISIONING_GAP_AUDIT_DEV575_RU.md)

**Статус:** обязательный блокирующий implementation gate; production provisioning не принят. Документ фиксирует отсутствующую production-композицию Host ↔ Station Runtime, credential/session authority, admission, manifest trust, UDS/Named Pipe endpoint managers и положительные E2E критерии Windows/Linux.

## Единая матрица соответствия Niagara 5 ↔ AVIC

[Единая матрица требований, фактической реализации, интеграции, тестов и готовности](../MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md).

Матрица является единственным источником readiness по драйверам. Архитектурное описание, наличие исходника или зелёная сборка отдельного модуля не считаются функциональной приёмкой.

## Правило сохранения архитектуры

Новые функции, PR, изменения контрактов и тесты, затрагивающие Engineering Core, FBD, точки, протоколы, сеть, AI, Station Artifact, Runtime или deployment, обязаны ссылаться на применимые ADR и проходить архитектурную проверку. Статусы SPECIFIED, IMPLEMENTED, TESTED и ACCEPTED указываются отдельно. Наличие ADR фиксирует требование, но не означает, что функция уже реализована или принята по E2E.

## Изменение решений

Архитектурное решение нельзя молча обходить или заменять реализацией. Изменение требует отдельного ADR/явного пересмотра существующего ADR, описания причин, последствий, миграции и тестов совместимости.

- [ADR: Rust FBD Engine — типовая система, компилятор, IR и Scheduler](../../AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/docs/architecture/ADR_RUST_FBD_ENGINE_RU.md) — нормативная целевая архитектура FBD в Rust; Python не исполняет FBD.
