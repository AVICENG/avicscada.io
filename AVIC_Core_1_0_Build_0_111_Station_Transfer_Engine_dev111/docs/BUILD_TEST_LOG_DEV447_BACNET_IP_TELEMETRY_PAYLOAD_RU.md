# DEV447 — BACnet/IP telemetry payload encoder

Дата: 2026-12-02  
Статус: IMPLEMENTED / NOT YET CONNECTED TO TRANSPORT

## Сделано

Добавлен C модуль telemetry_batch.h/.c, формирующий payload по существующему Rust Worker Data Plane schema v1:
- root: schema_version=1, items;
- item: point_id, value, quality, sequence, source_timestamp_ns, status_flags;
- value копируется из результата строгого BACnet application value decoder;
- GOOD может быть сформирован только при наличии typed_value.value и typed_value.value_type, то есть после успешного decode path;
- point_id проверяется на непустое значение, длину и управляющие символы;
- sequence обязан быть ненулевым и представимым в JSON integer;
- source timestamp опционален: BACnet ReadProperty ACK не содержит timestamp источника, поэтому неизвестное время передаётся как JSON null; Rust Host отдельно добавляет receive/server timestamps.
- никакие source_id, generation или host timestamps не принимаются от BACnet payload: их должен добавить trusted Rust ingress.

Добавлены C tests на корректную сериализацию и fail-closed поведение. CMake подключает encoder к BACnet Worker и регистрирует CTest target.

## Ограничения

DEV447 пока не вызывает encoder из do_read и не отправляет сформированный payload по UDS/Named Pipe. Для этого ещё нужны trusted point binding manifest (BACnet object/property → AVIC point_id), Worker endpoint descriptor из Rust Host, sequence policy, trusted endpoint descriptor и интеграция transport send + admission ACK. Discovery events отдельно не подключены.

## Результат по статусам

- SPECIFIED: Rust decoder ожидает schema v1 и injects source_id/generation/receive/server timestamps на Host side.
- IMPLEMENTED: C payload encoder и unit tests; CMake build/test registration.
- TESTED: source/CMake/CTest target проверены по GitHub tree; локальная CMake configure/build и CTest не запускались; DEV448–450 source changes также пока не собраны. На exact HEAD workflow runs/status пока не обнаружены.
- ACCEPTED: нет. End-to-end BACnet/IP telemetry ещё не работает и не должна считаться включённой.

## DEV448–450 — корректная семантика и межъязыковой контракт source timestamp

Исправлен C encoder: `source_timestamp_ns=0` теперь сериализуется как JSON null, а не отвергается и не подменяется временем приёма. Ненулевые значения по-прежнему проверяются на диапазон JSON integer. C unit test проверяет оба варианта. DEV449 отдельно исправляет ownership JSON: для неизвестного времени используется borrowed JSON null, а ненулевое значение передаётся через `json_object_set_new`, чтобы не оставлять лишнюю ссылку. DEV450 добавляет Rust regression test на явный JSON null: source timestamp остаётся unknown, при этом GOOD остаётся GOOD только для успешно декодированного typed value. Rust ingress независимо внедряет Host receive/server timestamps.

## Следующий шаг

Подключить encoder к успешному BACnet ReadProperty path через trusted binding manifest, затем отправлять batch существующим avic_worker_uds_send_telemetry_with_retry / Named Pipe equivalent. ACK трактовать только как ingress admission; Rust Station Runtime остаётся владельцем quality/freshness и публикации Point Runtime.
