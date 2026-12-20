# DEV451–464 — BACnet/IP ReadProperty → Worker Data Plane publisher и Runtime point allowlist

Дата: 2026-12-02  
Статус: C PATH IMPLEMENTED / HOST DESCRIPTOR HANDOFF NOT IMPLEMENTED / NOT TESTED

## Сделано

- Добавлен `telemetry_publisher.h/.c` — отдельный C модуль BACnet Worker, использующий общий Worker Data Plane v1 frame codec и platform transport SDK.
- Конфигурация publisher принимается только внутри существующего authenticated Supervisor `configure` IPC envelope. Принимаются endpoint, ожидаемая PID и platform peer identity, bounded timeouts и point binding manifest.
- Manifest связывает точный BACnet tuple `object_type + object_instance + property_id + array_index` с AVIC `point_id`. Дубликаты BACnet tuple и повторное использование point_id отклоняются. При отсутствии array_index используется BACnet ARRAY_ALL.
- При успешном ReadProperty ACK и успешном typed application-value decode вызывается publisher. Только точное совпадение tuple публикуется; немаппированный read остаётся обычным engineering read и помечается `telemetry_delivery=unmapped`.
- Publisher формирует immutable Data Plane v1 frame с Worker ID и Generation из Supervisor IPC scope, sequence/correlation, typed value и source timestamp null (BACnet ReadProperty ACK не даёт source timestamp).
- Используется общий Linux UDS / Windows Named Pipe sender с peer PID + UID/GID или SID validation и bounded retry. Повторяется тот же frame. ACK трактуется только как ingress admission, в ответе IPC теперь явно используется `ingress_admitted`.
- Ошибка отправки/отказ ingress для mapped point возвращает `TELEMETRY_INGRESS_REJECTED`; значение не объявляется доставленным.
- Добавлены C unit tests на disabled mode, valid descriptor parsing, отсутствие точного binding, partial descriptor и duplicate tuple rejection.
- Rust WorkerIngressHub получил обязательный Artifact point allowlist для trusted enqueue: point IDs валидируются, пустой allowlist запрещён, повторные ID запрещены, неизвестный point_id отклоняется до ACK/enqueue.
- UDS и Windows Named Pipe endpoint manager registration API теперь требует передать allowlist при регистрации Worker. Legacy/local unbound enqueue не может быть опубликован в Station Runtime.
- Rust regression tests покрывают отсутствие allowlist и попытку публикации point_id вне allowlist.
- C и Rust point_id length limits выровнены на 128 байт; управляющие символы отклоняются.
- DEV456: проверены диапазоны PID/UID/GID перед приведением к native types, чтобы не допустить signed overflow или truncation в peer identity descriptor.
- DEV457: C Worker проверяет, что Data Plane descriptor содержит ровно его Worker ID и текущий Supervisor Generation; stale/mismatched descriptor отклоняется до публикации.
- DEV458: Linux UDS Endpoint Manager и Windows Named Pipe Endpoint Manager умеют формировать Host-owned client descriptor с endpoint, Runtime PID, UID/GID или SID, bounded timeouts, Worker ID и Generation. Добавлены regression tests на выдачу descriptor.
- DEV459: Windows descriptor builder дополнительно сверяет зарегистрированный Host SID с TokenUser текущего Runtime процесса; Rust allowlist cap выровнен с C manifest capacity (4096).
- DEV460: PreparedWorkerInstance получил Rust-only `inject_data_plane_descriptor`: строгая проверка descriptor schema, Worker ID, PID, endpoint/timeouts, platform peer identity и Generation перед добавлением в initial configure payload. Добавлены tests valid injection и Worker ID mismatch rejection.
- DEV461: C Worker различает Data Plane disabled, unmapped BACnet tuple и ingress-admitted ACK; read result больше не называет отсутствие конфигурации просто unmapped.
- DEV462: HostInstanceTable разрешает прикреплять endpoint descriptor только к Prepared instance; после Active и после первого attach повторная замена запрещена.
- DEV463: добавлена единая provisioning операция для descriptor + point_bindings. Rust проверяет 1..4096 записей, диапазоны BACnet tuple, уникальность tuple/point_id, управляющие символы и нормализует omitted array_index в тот же sentinel, что использует C. Метод возвращает точный список point IDs, который Runtime должен использовать для ingress allowlist.
- DEV464: удалены unchecked JSON unwraps из parser compiled point manifest; числовые поля читаются один раз после строгой проверки диапазонов.
- CMake подключает publisher к BACnet Worker и регистрирует publisher CTest.

## Архитектурные границы и незакрытые задачи

1. **Runtime descriptor handoff пока не подключён.** Rust UDS/Named Pipe managers теперь умеют сформировать Host-owned descriptor, но нет завершённого orchestration пути, который безопасно добавляет его в Supervisor configure envelope после регистрации endpoint и до запуска poll/read. Поэтому новый publisher не включится в реальной установке, пока Host не передаст эти поля.
2. **Point allowlist gate реализован, но его загрузка из Artifact ещё не интегрирована.** WorkerIngressHub сверяет каждый point_id с allowlist, переданным Host при регистрации UDS/Named Pipe Worker, и отклоняет отсутствие allowlist. Однако Host orchestration пока не извлекает manifest из активного Station Artifact и не передаёт один и тот же compiled manifest одновременно C Worker и Rust ingress. До этого production registration path не должен открывать endpoint.
3. C publisher пока публикует только после явного ReadProperty IPC вызова. Периодический poll scheduler, freshness timeout → COMM_LOST/STALE и автоматическая диагностика коммуникации ещё не подключены.
4. BACnet Status_Flags пока не читаются отдельным ReadProperty запросом; текущий encoder передаёт 0. Это не доказательство, что device Status_Flags очищены. Отдельное чтение/кэширование status flags требуется до полного качества production.
5. Discovery events не передаются через Data Plane. Write path остаётся disabled.

## Статусы

- SPECIFIED: общий Worker Data Plane v1; Linux UDS / Windows Named Pipe; trusted Worker ID/Generation; ACK = ingress admission.
- IMPLEMENTED: C publisher, exact BACnet tuple lookup, frame encode/send/retry, ReadProperty hook, CMake wiring и тестовые исходники.
- IMPLEMENTED: Rust ingress point allowlist gate and endpoint registration API requiring allowlist.
- IMPLEMENTED: Rust Host UDS/Named Pipe descriptor builders; C Worker ID/Generation fencing.
- NOT IMPLEMENTED: вызов PreparedWorkerInstance::inject_data_plane_descriptor в Host startup orchestration; Host Control → attach_data_plane_provisioning orchestration из доверенного Station Runtime канала; передать возвращённый point ID allowlist в Runtime registration; poll scheduler; Status_Flags acquisition; discovery event path.
- TESTED: только проверка исходников и регистрации CMake/CTest по GitHub. Локальный CMake configure/build/CTest и Rust tests не запускались. DEV451–464 tests только добавлены/обновлены в исходниках.
- ACCEPTED: нет. End-to-end BACnet/IP telemetry не принимается как готовая или production-ready.

## Следующий этап

Rust-owned handoff: Station Runtime descriptor builders уже выдают endpoint + Runtime peer identity + Worker ID/Generation; следующий шаг — orchestration, которое после согласования ACTIVE binding добавляет этот descriptor в Supervisor configure без возможности подмены Python/Core; Artifact compiler должен выпускать единый immutable point manifest, который Host передаёт C Worker и использует для register_worker_with_point_allowlist. Проверить, что endpoint не активируется до совпадения обоих manifest и Artifact ID/Generation. После этого — Linux и Windows exact-head build, CTest, Rust tests и fault/restart/lease tests.


## Уточнение статуса по последующей реализации Host Control (2026-12-20)

Исторический статус выше фиксирует состояние DEV451–464 на момент аудита. В текущей ветке PR #278 часть перечисленных тогда блокеров уже закрыта последующими Rust-изменениями:

- `provision_driver_instance_transaction` разрешает immutable Artifact manifest, проверяет Station/Project/Worker/Artifact identity, Generation, протокол и полное совпадение `point_ids` с `point_bindings`; регистрирует Runtime lane с тем же allowlist и сохраняет проверенный manifest.
- `StagedStartDriverInstance::provision_ready` после READY измеряет process identity, подготавливает endpoint, выполняет Runtime prepare/worker_ready/activate handshake, сверяет binding и Generation/Epoch, создаёт и arm-ит endpoint, формирует Host-owned descriptor и передаёт descriptor + bindings в `inject_data_plane_provisioning` до продолжения Worker configure/start.
- `commit_active` прикрепляет descriptor и point manifest к Host instance только после подтверждения RUNNING.
- Rollback disarm/revoke/reap и quarantine тестируются для staged start; отдельные Linux UDS и Windows Named Pipe fault-injection сценарии проверяют отказ endpoint activation и безопасную очистку.
- WorkerIngressHub требует point allowlist, проверяет trusted session/generation и не допускает публикацию point_id вне manifest.

Поэтому пункты «Host descriptor handoff не подключён» и «Host не передаёт allowlist в Runtime» для текущего HEAD больше не являются корректным описанием исходников; считать их закрытыми можно в пределах Host orchestration и соответствующих Rust tests.

**Оставшийся BACnet/IP acceptance gap:** текущий BACnet C Worker integration test `bacnet_ip_worker_supervisor.rs` доказывает Rust Supervisor lifecycle, BACnet UDP COV delivery/ACK и COV RPC через UDS; C publisher имеет собственные unit tests. Но отдельного exact-head теста, который запускает BACnet/IP C Worker, выполняет ReadProperty против BACnet/IP simulator, принимает именно `TELEMETRY_BATCH` через реальный Rust Station Runtime ingress и затем проверяет обновлённый Point Runtime snapshot, в этой проверке не обнаружено. Именно этот тест, вместе с Linux UDS и Windows Named Pipe acceptance, остаётся обязательным до объявления BACnet/IP telemetry end-to-end закрытой.

Python в целевой архитектуре не участвует: конфигурация, Artifact manifest, lifecycle и Point Runtime принадлежат Rust; BACnet protocol I/O остаётся в C Worker.


## DEV578 — добавлен сквозной BACnet/IP ReadProperty → Station Point Runtime acceptance test

Дата: 2026-12-20  
Кодовый HEAD на момент добавления: `8074fdc7dcc16ad19db11193bee0efe2caa094d1`

Добавлен ignored Linux integration test:
`rust/avic-system-runtime/src/worker_uds.rs::tests::real_bacnet_ip_readproperty_updates_station_point_runtime`

Тест использует реальный BACnet C Worker и pinned BACnet/IP simulator, поднимает StationRuntimeControlService и ACTIVE Worker binding, передаёт Host-owned Data Plane descriptor + точный BACnet point manifest в C Worker, выполняет Who-Is/I-Am и ReadProperty(Device, 123, Object_Name), принимает TELEMETRY_BATCH через Rust WorkerUdsEndpoint и проверяет canonical Point snapshot через Station Runtime owner API.

Acceptance assertions:
- C Worker отвечает `discover_result` и `read_result`;
- mapped ReadProperty получает `telemetry_delivery=ingress_admitted` от Rust UDS ingress;
- endpoint принимает ровно один point sample;
- Station Point snapshot существует, содержит непустое строковое значение, `Good` quality, ожидаемые source_id и Station Generation.

Тест помечен `#[ignore]`, чтобы обычный Rust workspace CI не требовал simulator/Worker окружение; BACnet/IP CI запускает его явно с `--ignored --exact` после сборки pinned simulator. Python не используется.

**Статус acceptance:** IMPLEMENTED IN TEST SOURCE / CI PENDING. До успешного выполнения exact-head Linux job этот тест не засчитывается как PASS. Windows UDS/Named Pipe production acceptance остаётся отдельной проверкой; текущий новый сквозной simulator test Linux-only.
