# MQTT C Worker — журнал разработки DEV031

Дата контрольной точки: 2026-12-03  
Ветка: `work/mqtt-c-worker-dev001`  
Репозиторий: `AVICENG/avicscada.io`

## Текущая контрольная точка

Последний HEAD ветки на момент обновления: `f850a56dd4f5872d8f9857b785d115f5bb2cb549` (последующие изменения в этом документе не затрагивали runtime-код).

- CI #38, SHA `9a6bec84e88f270b4f678cd099c9b912a2323938`: Linux build + CTest — PASS; ASan/UBSan — PASS; Windows job ещё выполняется на шаге установки OpenSSL.
- CI #46, SHA `f850a56dd4f5872d8f9857b785d115f5bb2cb549`: pending; результатов по этому SHA ещё нет.
- CI #38, SHA `9a6bec84e88f270b4f678cd099c9b912a2323938`: Linux и ASan/UBSan прошли; Windows job остаётся на установке OpenSSL, поэтому общий run не завершён.
- CI PASS для последнего HEAD не заявляется.

## Реализовано в ветке

1. MQTT 3.1.1 read-only C Worker на Eclipse Paho C.
2. STOP v1 с точным ACK, drain очереди, EOF и запретом trailing IPC bytes.
3. Строгая проверка MQTT topic filters, включая допустимые пустые уровни, wildcard placement, QoS и однозначность point bindings.
4. Typed JSON decoders: `json-number`, `json-boolean`, `json-string`.
5. Отклонение неизвестных полей, embedded NUL в строковых bindings и malformed topic buffers.
6. Общий Worker Data Plane C SDK подключён как единственный framing/transport implementation: Linux UDS и Windows Named Pipe.
7. Новый `mqtt_telemetry_publisher` формирует строгий TELEMETRY_BATCH v1:
   - `schema_version=1`;
   - `point_id`, typed `value`, explicit `quality=GOOD`, per-point `sequence`;
   - `source_timestamp_ns=null`, когда источник не предоставил время;
   - `status_flags=0`.
8. Frame содержит Worker ID, Station Generation, sequence и correlation ID. Для повтора сохраняются исходные байты; применяется общий ограниченный retry API.
9. Data Plane descriptor проверяет Worker ID, generation, epoch/runtime-generation, session ID, endpoint и OS peer identity parameters. Endpoint должен быть локальным и иметь ожидаемое пространство имён.
10. MQTT samples передаются из bounded callback queue отдельным writer thread напрямую в Station Runtime Data Plane. Supervisor stdout IPC остаётся для lifecycle/status/diagnostics; telemetry samples через него не проксируются.
11. Configure требует Supervisor READY handshake и post-activation Data Plane descriptor. Без descriptor конфигурация закрывается fail-closed. Start без READY/configuration запрещён.
12. Добавлены C tests для payload schema, type validation, descriptor binding, generation mismatch, отсутствующего descriptor и некорректного endpoint namespace.

## Архитектурные ограничения

- Rust Supervisor остаётся единственным владельцем OS process lifecycle.
- Rust Station Runtime остаётся владельцем canonical PointValue, quality, generation/sequence admission и публикации в Point Runtime.
- MQTT C Worker не имеет command/publish path; `write` и `publish` запрещены.
- MQTT callbacks не выполняют сетевую передачу Data Plane; они только формируют bounded events для writer thread.
- ACK Data Plane означает только admission в bounded Runtime ingress lane, а не WAL commit, Historian commit или физический readback.
- Descriptor должен поступать только после Runtime ActivateBinding. CI smoke использует синтетический descriptor исключительно для проверки IPC/config parsing и не является интеграционным тестом с настоящим Runtime endpoint.

## Не реализовано / не принято

- Настоящий Rust Supervisor → MQTT C Worker → Rust Station Runtime end-to-end запуск с реальным staged startup descriptor.
- Реальный Rust UDS E2E и Windows Named Pipe E2E именно для MQTT Worker. Общий SDK E2E сам по себе не доказывает интеграцию MQTT Worker.
- MQTT broker integration matrix: TLS hostname/CA failure, reconnect, broker restart, QoS 0/1/2, retained, duplicate, session persistence, subscription restore и LWT.
- SecretStore handoff, mTLS и ротация credentials/certificates.
- Durable Store-and-Forward/WAL receipt. Текущая очередь Worker volatile и ограничена; нельзя заявлять гарантированную доставку при аварийном завершении.
- Политика deduplication MQTT message identity; frame sequence/correlation защищают транспортный повтор, но не заменяют дедупликацию повторных MQTT публикаций.
- Полная quality/freshness policy при потере broker connection и длительном отсутствии samples.
- Fault-injection, flood/fairness, queue saturation и длительный reconnect acceptance.
- Аппаратная/полевaя проверка и production Driver Admission Gate.

## Следующие обязательные шаги

1. Дождаться полного CI для SHA `8a68ad3` на Linux, Windows и ASan/UBSan; исправить все реальные ошибки, не ослабляя тесты.
2. Провести C MQTT Worker ↔ реальный Rust endpoint E2E на Linux и Windows.
3. Сверить staged startup wiring: endpoint создаётся после READY, descriptor инжектируется после ActivateBinding, старый generation не может продолжить публикацию.
4. Добавить broker integration tests и QoS/reconnect/session/dedup matrix.
5. Доказать callback isolation, bounded queues, backpressure и корректную деградацию quality.
6. После этого отдельно оценивать readiness; до прохождения всех gates статус — PARTIAL / NOT PRODUCTION READY.
