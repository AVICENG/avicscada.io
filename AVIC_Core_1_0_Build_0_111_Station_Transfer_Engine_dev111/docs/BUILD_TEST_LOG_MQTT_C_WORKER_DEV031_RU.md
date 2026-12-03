# MQTT C Worker — журнал разработки DEV049

Дата контрольной точки: 2026-12-03  
Ветка: `work/mqtt-c-worker-dev001`  
Репозиторий: `AVICENG/avicscada.io`

## Текущая контрольная точка

Последний подтверждённый HEAD на момент обновления: `a538b199d6d185272ba7ede88eec213dfb62d27b` (DEV044).

- DEV038 добавил Linux integration harness с реальным Mosquitto TLS broker и тестовым UDS ingress peer.
- DEV039 зарегистрировал broker integration test в CTest только на Linux.
- DEV040/041 добавили Mosquitto и mosquitto-clients в Linux CI jobs и включили новый harness в path filters обоих push/PR триггеров.
- DEV042 исправил реальную ошибку компиляции в UDS endpoint validation: сравнение с NUL было записано как multi-character literal `'\\0'` вместо `'\0'`.
- CI #46, run `47154645245`, SHA `f850a56dd4f5872d8f9857b785d115f5bb2cb549`: ASan/UBSan build FAILED на указанной ошибке `-Werror=multichar`; Linux dependencies установлены, но Linux build завершился FAILED на тех же двух multi-character literals; Windows OpenSSL dependency installation завершилась, Windows configure выполняется; ASan/UBSan также FAILED на старом SHA. Этот run не является PASS.
- DEV044 удалил повторяющиеся строки path filter и повторную установку Mosquitto из workflow; проверены оба Linux install steps и оба trigger path lists.
- CI #47, SHA `1d8f01290f377199d3716a66683da7cbe1afd5f2`, отменён новым push.
- CI #48, run `47156405747`, SHA `196a3c62e7580f92280ed513dd27cb70102dc0ea`: отменён последующим push до старта job.
- CI #51, run `47156731023`, SHA `a538b199d6d185272ba7ede88eec213dfb62d27b`: PENDING; ожидает освобождения concurrency group после CI #46. В нём уже содержатся DEV038–DEV044 и исправленный NUL literal.
- CI #38, SHA `9a6bec84e88f270b4f678cd099c9b912a2323938`: все три job завершились успешно — Linux build/CTest, Windows MSVC build/CTest и ASan/UBSan. Это подтверждает только предыдущий SHA.
- CI PASS для DEV042 не заявляется.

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
13. Добавлен отдельный Linux broker integration harness:
    - поднимает локальный Mosquitto TLS listener;
    - создаёт временный CA и server certificate с SAN `DNS:localhost`;
    - публикует retained QoS 1 JSON number;
    - запускает настоящий MQTT C Worker, выполняет READY → Configure → Start;
    - принимает настоящий Worker Data Plane v1 frame через UDS, проверяет peer PID/UID/GID на стороне Worker и возвращает коррелированный ACK;
    - проверяет Worker ID, generation и точный TELEMETRY_BATCH JSON item;
    - завершает Worker через STOP v1.
14. Тестовый UDS peer — только test harness. Это не Rust Station Runtime и не подтверждение Rust E2E.

## Архитектурные ограничения

- Rust Supervisor остаётся единственным владельцем OS process lifecycle.
- Rust Station Runtime остаётся владельцем canonical PointValue, quality, generation/sequence admission и публикации в Point Runtime.
- MQTT C Worker не имеет command/publish path; `write` и `publish` запрещены.
- MQTT callbacks не выполняют сетевую передачу Data Plane; они только формируют bounded events для writer thread.
- ACK Data Plane означает только admission в bounded Runtime ingress lane, а не WAL commit, Historian commit или физический readback.
- Descriptor должен поступать только после Runtime ActivateBinding. Тест использует синтетический post-activation descriptor.
- Integration test включён только в Linux CTest. Windows продолжает проверять сборку, C tests и IPC smoke; отдельный Named Pipe broker E2E ещё не реализован.

## Не реализовано / не принято

- Настоящий Rust Supervisor → MQTT C Worker → Rust Station Runtime end-to-end запуск с реальным staged startup descriptor.
- Реальный Rust UDS E2E и Windows Named Pipe E2E именно для MQTT Worker.
- Отрицательные TLS проверки: неизвестный CA, hostname mismatch, просроченный сертификат.
- Broker restart/reconnect acceptance, QoS 0/1/2 matrix, retained edge cases, duplicate delivery, session persistence, subscription restore и LWT.
- SecretStore handoff, mTLS и ротация credentials/certificates.
- Durable Store-and-Forward/WAL receipt. Текущая очередь Worker volatile и ограничена; нельзя заявлять гарантированную доставку при аварийном завершении.
- Политика deduplication MQTT message identity; frame sequence/correlation защищают транспортный повтор, но не заменяют дедупликацию повторных MQTT публикаций.
- Полная quality/freshness policy при потере broker connection и длительном отсутствии samples.
- Fault-injection, flood/fairness, queue saturation и длительный reconnect acceptance.
- Аппаратная/полевaя проверка и production Driver Admission Gate.

## Последняя проверка выполнения CI

На повторной проверке CI #46 Linux dependency step завершился успешно, но Linux build FAILED при компиляции `mqtt_telemetry_publisher.c` из-за двух символов обратного слеша в C NUL literal; CTest не запускался. Windows OpenSSL dependency installation завершилась, Windows configure выполняется. ASan/UBSan также FAILED на той же старой версии source. В текущем source branch в этих двух местах находится корректный `\\0` C escape; этот исправленный source ещё не принят CI. CI #51 остаётся pending, поэтому результат broker integration test пока отсутствует.

## Следующие обязательные шаги

1. Получить завершённые Linux, Windows и ASan/UBSan результаты CI для DEV044; разобрать все ошибки по логам.
2. Подтвердить broker integration test отдельным успешным CTest логом, включая проверку TLS hostname и фактический UDS ACK.
3. Добавить отрицательные TLS сценарии (wrong CA/hostname), затем broker restart/reconnect и QoS/session matrix.
4. Провести C MQTT Worker ↔ реальный Rust endpoint E2E на Linux и Windows.
5. Сверить staged startup wiring: endpoint создаётся после READY, descriptor инжектируется после ActivateBinding, старый generation не может продолжить публикацию.
6. Доказать callback isolation, bounded queues, backpressure, duplicate semantics и корректную деградацию quality.
7. После прохождения gates отдельно оценивать readiness; до этого статус — PARTIAL / NOT PRODUCTION READY.
