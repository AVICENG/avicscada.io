# AVAQ C Worker session provisioning — архитектурное решение

**Статус:** частично IMPLEMENTED, CI pending. Endpoint manager, OS-authenticated transport primitives и Station Runtime acquisition owner существуют; интеграция staged-start Host ↔ Supervisor ↔ C Worker и BACnet AVAQ main loop ещё не завершены. Не считать acquisition production-ready.  
**Область:** Linux/Windows, BACnet/IP first increment.  
**Связанные компоненты:** Rust WorkerSupervisor, Host Control staged start, Station Runtime AVAQ endpoint, C AVAQ SDK v1, BACnet C Worker.

## 1. Назначение и разделение каналов

AVAQ — отдельный канал запросов сбора данных между Station Runtime и C Worker. Он не заменяет и не переиспользует:

- legacy stdio IPC — временный lifecycle/control канал (initialize, READY, configure, start, heartbeat, stop) на период миграции;
- AVWK — отдельный telemetry/diagnostic канал Worker → Host;
- AVAQ — read dispatch и typed read results Station Runtime ↔ C Worker.

Нельзя помещать AVAQ endpoint в поле `data_plane`, если оно описывает AVWK. Конфигурация AVAQ должна иметь отдельное поле `acquisition` и отдельный endpoint lease/manager.

## 2. Нормативная последовательность запуска

1. Rust Supervisor запускает проверенный C Worker в состоянии startup-paused.
2. Worker проходит текущий lifecycle handshake и сообщает READY. READY сам по себе не разрешает acquisition.
3. Host получает PID, process-start token и executable digest из удерживаемого OS process handle/kernel record. Идентичность из Worker payload не принимается.
4. Host/Station Runtime создаёт новую acquisition session: Station ID, Artifact ID/Generation, Worker ID, Driver Instance ID, новый Worker Epoch и уникальный Session ID.
5. Отдельный AVAQ endpoint manager создаёт disarmed endpoint для точного Worker process identity и session. Endpoint закрыт от посторонних процессов: Linux UDS peer credentials + start token; Windows Named Pipe client PID + process creation token + TokenUser SID.
6. Rust Station Runtime подтверждает binding ACTIVE. Только после этого endpoint manager arm-ит listener и выдаёт descriptor.
7. Host валидирует descriptor и добавляет его в отдельное поле `acquisition` configure payload. Descriptor содержит endpoint, expected Station Runtime server PID/start token и платформенные credentials, bounded connect/I/O timeouts, Worker ID, Artifact Generation, Runtime Generation/Epoch и Session ID.
8. C Worker валидирует descriptor, проверяет соответствие своей provisioned identity и подключается к AVAQ endpoint во время Configure. C-клиент аутентифицирует сервер по kernel identity. Отдельный прикладной READY frame не вводится: успешное подключение ещё не считается достаточным само по себе.
9. Rust endpoint task проверяет kernel-reported PID/UID/GID/process-start token (Linux) либо PID/process-creation token/SID (Windows), получает текущий ACTIVE control binding и устанавливает authenticated acquisition session в Station Runtime. Только после успешной установки Runtime binding endpoint task сигнализирует Host `session-ready`.
10. Host staged-start ждёт `session-ready` с конечным deadline. Configure response от C Worker подтверждает, что клиент завершил подключение, но разрешение START выдаётся только после отдельного подтверждения от Rust endpoint manager. При timeout или ошибке Host не разрешает START и выполняет rollback. После успешного START acquisition endpoint lease переводится в committed ownership. AVWK telemetry остаётся отдельным каналом.

Если любой шаг до подтверждённого AVAQ handshake завершается ошибкой или timeout, staged start откатывается: endpoint disarm/revoke, session revoke, Worker stop/reap, подтверждение process reaped. START и polling не разрешаются.

## 3. Работа и отказ

- Один AVAQ connection обслуживает один Worker и одну Session/Epoch.
- C Worker не переподключается сам и не повторяет незавершённые запросы после I/O failure.
- Потеря AVAQ канала переводит Worker acquisition в fault/quarantine; Station Runtime не принимает результаты старой сессии.
- Supervisor закрывает endpoint, останавливает и подтверждённо reap-ит старый процесс, затем создаёт новый процесс и новую Session/Epoch.
- Endpoint slot и физический scheduling-domain slot не освобождаются только из-за истечения read deadline.
- ACK/NACK и ProtocolResponse не считаются физическим readback. Только валидированный ReadResult обновляет Point/Signal Runtime.
- Command/write path не входит в этот increment; BACnet Worker остаётся read-only.

## 4. Обязательные проверки

### Descriptor и binding
- Reject missing/unknown fields, invalid endpoint, timeout outside 1..60000 ms.
- Reject Worker ID, Artifact Generation, Runtime Epoch or Session ID mismatch.
- Reject server PID/start token/SID/UID/GID mismatch.
- Reject stale generation/session and replayed sequence/correlation.
- Prove AVAQ descriptor is separate from AVWK `data_plane`.

### Lifecycle
- START is impossible before authenticated AVAQ session-ready acknowledgement.
- Endpoint preparation/activation failure causes complete rollback.
- Timeout, Worker crash and host restart fence old session.
- Restart requires a strictly newer Epoch and new Session ID.
- Endpoint cleanup and Worker reap are bounded and observable.

### Platform
- Linux: UDS permissions, SO_PEERCRED, process start token, finite connect/read/write deadlines.
- Windows: protected Named Pipe DACL, remote-client rejection, client PID, process creation token, SID, finite overlapped I/O deadlines.
- Windows CI is mandatory; Linux CI alone is insufficient.

### End-to-end BACnet/IP
- Rust dispatch → AVAQ READ_REQUEST → C DISPATCH_ACCEPTED → BACnet ReadProperty → typed READ_RESULT → Rust ingress.
- Validate object/property/array binding and value encoding.
- Verify timeout/error quality mapping and stale-session rejection.
- Verify AVWK telemetry remains independent.
- Hardware-in-the-loop against a real BACnet/IP device before field-readiness acceptance.

## 5. Текущий статус

| Элемент | Статус |
|---|---|
| AVAQ frame v1 C codec and Linux/Windows client transport sources | IMPLEMENTED, CI pending |
| Rust AVAQ channel/session validation and Station Runtime endpoint tasks | IMPLEMENTED, CI pending |
| BACnet/IP strict typed AVAQ request/result contract | IMPLEMENTED, narrow first slice |
| AVAQ endpoint dispatch-task registry, descriptor validation, explicit stop/join | IMPLEMENTED; bind factories available for Linux/Windows |
| Authenticated peer + Runtime session-ready signal and START gate API | IMPLEMENTED in transport manager; not wired into Supervisor CONFIGURE/START state machine |
| Separate `acquisition` descriptor injection into the staged Host/Supervisor Configure path | NOT IMPLEMENTED; generic full-config injection exists, but no AVAQ-specific merge/validation/readiness gate is wired |
| Host-created Linux UDS / Windows Named Pipe endpoint bind factory and Host-measured server descriptor | IMPLEMENTED as manager APIs; not called by production staged-start flow |
| C BACnet Worker AVAQ connect/handshake and lifecycle READY acknowledgement | NOT IMPLEMENTED |
| BACnet ReadProperty over AVAQ main loop | NOT IMPLEMENTED |
| End-to-end Windows/Linux CI and hardware validation | NOT TESTED |

No component in this document is considered field-ready until the corresponding tests pass on the current commit and the hardware-in-the-loop checks are accepted.

## 6. Дополнение: фактический BACnet Worker срез и следующий integration boundary

### 6.1 Что добавлено после базового ADR

В ветке PR #186 присутствуют отдельные C-компоненты:

- bounded BACnet AVAQ admission queue: 32 pending entries и один active single-flight slot;
- проверка полного request identity (Station, Artifact, Generation, Worker, Driver Instance, Epoch, Session, Task, Dispatch Sequence, Correlation ID);
- duplicate rejection для active и pending requests;
- проверка NUL termination строковых полей до строковых сравнений;
- явные transaction states ReadProperty: PENDING, SUCCESS, MALFORMED_ACK, ERROR, ABORT, REJECT, TSM_TIMEOUT, CLOCK_FAILURE;
- выделенный `bacnet_owner_step()` для ограниченной итерации обслуживания BACnet stack.

Это отдельные implementation slices. Они **не означают**, что AVAQ уже подключён к действующему lifecycle IPC или что ReadProperty выполняется через AVAQ.

### 6.2 Ограничения текущего кода

- `main()` всё ещё обслуживает legacy lifecycle IPC своим текущим способом.
- `do_read()` всё ещё синхронно ожидает BACnet transaction и удерживает вызывающий путь.
- Queue не подключена к `bacnet_owner_step()` и к живому AVAQ receive loop.
- `PROTOCOL_RESPONSE` frame и финальная сериализация `READ_RESULT`/NACK из BACnet owner loop не завершены.
- Queue является single-owner структурой; mutex/concurrent mutation не добавлять. Любой transport ingress должен передавать событие owner loop через отдельную bounded ingress queue.
- Transaction state module не заменяет BACnet stack TSM; он хранит и проверяет прикладное состояние одного ожидаемого ReadProperty invoke.
- Эти изменения не дают оснований объявлять BACnet AVAQ end-to-end, Windows build или HIL проверенными.

### 6.3 Обязательный следующий порядок интеграции

1. Ввести отдельный Host-owned `AcquisitionSessionProvisioner` contract. Он должен принимать только ACTIVE opaque Runtime binding и measured Worker ProcessIdentity; caller не может передавать PID/SID/UID или endpoint path как доверенные данные.
2. Реализовать платформенные adapters: Linux UDS и Windows Named Pipe. Они создают/arm endpoint, формируют отдельный `acquisition` descriptor и владеют transport task/lease независимо от AVWK `data_plane`.
3. Разделить staged-start на фазы `AwaitReady → AwaitAcquisitionSessionReady → AwaitRunning`. После CONFIGURE Worker подключает AVAQ; START запрещён до подтверждения authenticated peer и установки Session в Station Runtime.
4. Сделать rollback симметричным: остановить/закрыть AVAQ transport task, revoke exact Runtime session, disarm endpoint, STOP/reap Worker, подтвердить Runtime reap; при неопределённости сохранять quarantine.
5. Только после lifecycle gate подключать C AVAQ client к BACnet owner loop. Основной IPC loop не должен ожидать ReadProperty; owner loop получает bounded requests, выполняет BACnet stack работу и возвращает typed terminal result.
6. Пройти Linux + Windows CI, затем HIL с реальным BACnet/IP устройством. До этого статусы остаются NOT TESTED / NOT ACCEPTED.

Нельзя сокращать порядок путём запуска Worker до AVAQ session-ready или объединения AVAQ descriptor с AVWK `data_plane`.

## 7. Supervisor CONFIGURE → START barrier — implementation slice

Commit `6477539` adds two explicit Supervisor APIs:

- `configure_startup_and_pause_before_start(worker_id)`: dispatches CONFIGURE from authenticated READY, then synchronously restores the startup pause while the Worker is in `AwaitConfigure`. Once the matching `configured` response arrives, the lifecycle moves to `NeedStart`, but the watchdog cannot dispatch START while the pause remains set.
- `resume_startup_after_configure(worker_id)`: accepts START permission only for a Worker that is still READY, has acknowledged CONFIGURE, and remains paused at `NeedStart`. It then dispatches START.

The existing `resume_startup()` remains available for legacy callers; staged AVAQ provisioning must use the split APIs, not the legacy combined resume path.

A Supervisor unit test exercises READY → CONFIGURE → configured ACK → paused `NeedStart` → explicit permit → START → RUNNING, including a watchdog tick while the AVAQ readiness barrier is closed.

**Scope:** this commit creates the Supervisor primitive only. Host Control does not yet call these APIs, the AVAQ descriptor is not yet injected as a separate Configure field, and no production AVAQ session-ready gate is wired. Therefore the staged lifecycle is not end-to-end implemented. CI for this commit has not yet returned results.
