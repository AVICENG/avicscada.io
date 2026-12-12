# AVIC — обязательный Architecture Change Gate

Дата: 30.11.2026  
Статус: нормативная процедура для каждого изменения  
Основной документ: `ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`

## 1. Приоритет

Каждое изменение AVIC Core, Runtime, драйвера, IPC, Worker SDK, Station Artifact, deployment, команды, хранения, UI/API, теста или CI обязано соответствовать нормативному ADR от 30.11.2026.

Если старый DEV-документ, код или тест противоречит ADR:
1. ADR имеет приоритет.
2. Противоречащий код помечается LEGACY / NON-EXECUTING либо исправляется отдельным изменением.
3. Если требуется изменить саму архитектуру, сначала оформляется отдельное ADR amendment с причиной, влиянием, миграцией и acceptance; реализация до принятия amendment не начинается.

## 2. Проверка до изменения

До редактирования кода автор обязан:
- прочитать ADR и связанные разделы;
- определить владельца каждого затронутого состояния/ресурса: Rust Supervisor, Rust Station Runtime или C Worker;
- определить, меняется ли Control Plane, Data Plane или оба;
- проверить, не появляется ли второй владелец процесса, точки, WAL, FBD Scheduler, команды или Generation;
- проверить языковую политику: C для всех протокольных драйверов без исключений; инженерная модель и orchestration принадлежат Rust;
- для command path проверить OWN / Authority / Lease → ARB → VALID, interlocks и разделение ACK/NACK/readback;
- для deployment проверить Artifact ID, Generation, stage/activate и fencing;
- для telemetry persistence проверить WAL ownership, volatile/durable ACK boundary, idempotency, atomic Point/Sequence publish и no-command-replay;
- определить Windows/Linux acceptance и negative/fault-injection cases.

## 3. Проверка после изменения

После изменения проверяется фактический diff, а не только намерение:
- новые импорты, процессы, очереди, файлы, API и фоновые циклы не нарушают ownership;
- Supervisor не получает telemetry hot path/WAL/Point Runtime/FBD/Command Engine;
- Rust Supervisor запускает и контролирует C Workers; Rust Station Runtime остаётся единственным владельцем durable persistence;
- Worker не получает прямой доступ к Point Runtime, RBAC, secrets, command arbitration или WAL;
- никакой источник команд не обходит Command Engine;
- ACK/NACK не выдаётся за физический readback или durable commit;
- нет смешения Artifact/Generation и нет silent fallback;
- тесты доказывают отказные сценарии, resource bounds и изоляцию соседних Workers.

Отсутствующий тест или непроверенная платформа трактуется как NOT PASSED. Документированное ограничение нельзя переименовать в готовую функцию.

## 4. Обязательный PR-шаблон

Каждый PR содержит все разделы:

```markdown
## Архитектурная сверка
- [ ] До изменения сверены действующие ADR
- [ ] Указаны затронутые компоненты
- [ ] После изменения фактический diff повторно сверён
- [ ] Для команд: OWN, Authority/Lease, ARB, VALID
- [ ] Для deployment: Release ID/Artifact ID/Generation
- [ ] Проверено разделение Control Plane / Data Plane
- [ ] Подтверждено разделение Rust core / C protocol workers / HTML5-JavaScript UI
- [ ] Проверены Windows/Linux и negative/fault-injection tests

**Затронутые ADR / разделы:**

**Почему изменение соответствует архитектуре:**

**Отклонения / legacy / временные обходы:**

**Результаты тестов и ограничения:**

**Статус готовности:**
```

Checkbox может быть отмечен только после фактической проверки. Не затронутый раздел должен быть объяснён, а не пропущен.

## 5. CI enforcement

- `.github/workflows/architecture-gate.yml` запускается на opened, synchronize, reopened и edited.
- Workflow проверяет наличие нормативного ADR и обязательных разделов, а также PR body.
- Gate обязателен для merge; failure блокирует PR.
- Workflow не заменяет Rust/C tests, security scans, Windows/Linux acceptance или hardware acceptance.
- Stacked PR branches обязаны наследовать идентичный Gate workflow и актуальную нормативную архитектуру.
- Изменение самого Gate требует проверки на положительный и отрицательный PR-body fixture.

## 6. Готовность

Architecture Gate PASS означает только наличие и корректную форму архитектурной сверки. Он не доказывает функциональную готовность, безопасность, durability, HA или hardware acceptance. Эти свойства подтверждаются отдельными тестами и документированными acceptance evidence.
