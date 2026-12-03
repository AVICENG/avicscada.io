# Host Control: ProvisionDriverInstance — контракт DEV489

Статус: **контракт запроса зафиксирован; production provisioning ещё не реализован**.

## Назначение

ProvisionDriverInstance — отдельная мутирующая операция Host Control v2 между RegisterDriverInstance и StartDriverInstance. Она запрашивает у единственного Rust Host owner-thread подготовку Data Plane для уже зарегистрированного DriverInstance.

## Wire contract

Операция: provision_driver_instance, версия HOST_CONTROL_MUTATION_VERSION (v2).

Payload содержит ровно шесть полей:

| Поле | Назначение |
|---|---|
| installation_id | Идентификатор установки |
| project_id | Идентификатор проекта |
| station_id | Идентификатор станции |
| driver_instance_id | Зарегистрированный инстанс |
| manifest_id | Ссылка на скомпилированный Station Artifact manifest |
| manifest_sha256 | SHA-256 manifest, 64 строчных hex-символа |

Сырые point_bindings, worker_id, PID, UID/GID, SID, endpoint path, generation, executable path и process arguments по Host IPC не принимаются.

## Обязательная последовательность реализации

1. **Resolve manifest.** Host использует доверенный локальный Station Artifact resolver. Он проверяет manifest_id, точный SHA-256, подпись/происхождение Artifact, принадлежность к installation/project/station/driver instance и соответствие профилю/протоколу. Не загружает произвольный путь из запроса.
2. **Check instance.** Владелец Host Control проверяет HostInstanceTable: инстанс зарегистрирован, Prepared, ещё не provisioned. worker_id и Artifact Generation берутся только из PreparedWorkerInstance, а не из запроса.
3. **Issue admission.** Station Runtime admission authority выдаёт DriverAdmissionApproval для точного Worker ID и протокола только после прохождения production evidence gate. Нельзя конструировать approval из cfg(test) evidence или пропускать admission gate.
4. **Create endpoint.** Host создаёт защищённый локальный endpoint с platform-specific ACL/identity: Linux UDS с private directory + peer credentials; Windows Named Pipe с ограниченным SID ACL. Endpoint принадлежит конкретному Worker и Runtime Generation.
5. **Register allowlist.** Через StationRuntimeControlClient Host вызывает владельца WorkerIngressHub (register_worker_lane) с approval и point_id, извлечёнными из проверенного compiled manifest. Никакой прямой mutable доступ к WorkerIngressHub из Host Control не допускается.
6. **Build descriptor.** Host формирует data_plane descriptor с реальными server PID и UID/GID либо SID, endpoint, worker_id, generation и bounded timeouts. Generation процесса после запуска остаётся Supervisor-owned; endpoint activation привязывается к точному process identity/start token из Runtime binding.
7. **Attach atomically.** Host вызывает HostInstanceTable::attach_data_plane_provisioning с descriptor и точным point_bindings из manifest. Если шаг завершается ошибкой, Host отзывает lane, закрывает endpoint и не разрешает Start.
8. **Activate after start.** StartDriverInstance запускает Worker только для provisioned instance, ожидает authenticated session/READY, затем Runtime получает актуальный process identity binding и endpoint manager активирует приём. ACTIVE нельзя выставлять только по факту supervisor.start().

## Ошибки и rollback

- Manifest отсутствует, digest/signature mismatch, неверная область или схема: отказ без изменения состояния.
- Instance не Prepared, уже provisioned либо не найден: отказ.
- Admission, endpoint, Runtime lane registration или attach failure: fail-closed; откатить все уже созданные ресурсы.
- Rollback не может очистить состояние Runtime: instance переводится в quarantine; Start запрещён.
- Повтор запроса с тем же manifest после успешного provisioning должен быть идемпотентным только при точном совпадении manifest digest, Worker ID и Artifact Generation. Другой manifest для уже provisioned поколения запрещён.
- STOP/revoke/lease expiry сначала деактивирует ingress binding/endpoint, затем завершает Worker и подтверждает OS reap. ACK не заменяет проверку завершения процесса.

## Текущая реализация DEV489

- Добавлен строгий Host Control v2 parser для provision_driver_instance.
- Payload допускает только manifest reference + SHA-256; произвольные point bindings отвергаются.
- Добавлены parser tests для валидного запроса, raw point bindings, неверного digest и запрета v1.
- Dispatch пока fail-closed: возвращает driver_instance_manifest_resolver_unavailable для prepared instance, поскольку HostControlRuntime ещё не получает Station Runtime admission client и доверенный manifest resolver.
- Поэтому этот коммит **не реализует production provisioning и не разрешает успешный Start**. Следующий этап — внедрить owner-thread provisioning dependencies, endpoint manager для Linux/Windows и rollback tests.