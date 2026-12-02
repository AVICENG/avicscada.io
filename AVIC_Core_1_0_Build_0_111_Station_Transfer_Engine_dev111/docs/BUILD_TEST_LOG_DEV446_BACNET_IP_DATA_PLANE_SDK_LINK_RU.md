# DEV446 — BACnet/IP: подключение общего C Data Plane SDK

Дата: 2026-12-02  
Статус: IMPLEMENTED BUILD-WIRING SLICE / TELEMETRY NOT YET CONNECTED

## Архитектурная цель

BACnet/IP C Worker использует единый worker-data-plane-v1 SDK. Запрещено создавать собственный BACnet wire format, отправлять телеметрию через Rust Supervisor или возвращать Python publisher.

Целевая цепочка:
BACnet/IP C Worker → authenticated UDS (Linux) / Named Pipe (Windows) → Rust Station Runtime → bounded WorkerIngressHub → Point Runtime.

## Изменение DEV446

Файл: native-workers/bacnet-c-worker/CMakeLists.txt

- Добавлен add_subdirectory для общего native-workers/worker-data-plane-v1.
- BACnet/IP executable линкуется с общими avic_worker_data_v1 и avic_worker_retry.
- Linux target линкуется с avic_worker_uds_client.
- Windows target линкуется с avic_worker_named_pipe_client.
- Для иных платформ конфигурация BACnet/IP C Worker завершается ошибкой вместо неявного fallback.
- Wire codec и транспорт не копируются в BACnet Worker.

Commit: ad8cc97ae3c54e6f287fe845b58690b8bc8bbd6d.

## Что НЕ заявляется

Это пока только build-wiring. В DEV446 ещё не реализованы:
- trusted Data Plane endpoint configuration, передаваемая Host/Supervisor в C Worker;
- проверка и привязка socket/pipe path, Host PID + UID/GID или SID, Worker ID и Generation на стороне BACnet Worker;
- point allow-list и отображение BACnet Device/Object/Property в AVIC point_id;
- формирование TELEMETRY_BATCH с typed values, quality, sequence и Status_Flags;
- отправка batch в Rust Station Runtime и admission ACK;
- discovery event path;
- end-to-end Linux/Windows acceptance.

Нельзя включать отправку без доверенного endpoint binding и Station Runtime admission. Python BACnet runtime не восстанавливается.

## Статус

- SPECIFIED: общий Data Plane v1 и Rust ingress contracts уже существуют.
- IMPLEMENTED: BACnet/IP CMake target теперь подключает общий C SDK и платформенный transport library.
- TESTED: не запускались CMake configure/build, CTest, Rust tests или CI на exact commit.
- ACCEPTED: нет; BACnet/IP telemetry остаётся отключённой до полного authenticated ingress.

## Следующий обязательный этап

Добавить в trusted BACnet Worker config отдельный строго валидируемый Data Plane descriptor, выданный Rust Host: endpoint, expected Host identity, Worker ID, Generation и ограниченный point binding manifest. Затем добавить bounded typed telemetry batch publisher в C Worker и провести его через существующий Rust UDS/Named Pipe endpoint с реальной Runtime admission. Не принимать endpoint identity или source_id из произвольной BACnet команды.
