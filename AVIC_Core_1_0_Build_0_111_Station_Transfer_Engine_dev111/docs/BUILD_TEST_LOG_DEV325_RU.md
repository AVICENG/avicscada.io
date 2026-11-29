# DEV325 — строгая проверка IPC v1 в Rust Supervisor

Дата: 29.11.2026  
Ветка: `runtime/supervisor-envelope-dev325`  
Статус: implementation branch; CI ожидается.

## Цель

Сделать Rust Supervisor участником проверки единого `avic.driver.ipc v1` контракта, а не прозрачным ретранслятором произвольных UTF-8 байтов.

## Изменения

- Добавлен `ipc::IpcEnvelope` parser на `serde_json`.
- Проверяется точная v1 schema из 14 обязательных полей; неизвестные и отсутствующие поля отвергаются.
- Проверяются contract/version, UUID message_id/worker_id/correlation_id, kind, scope identity lengths, positive generation/sequence, UTC RFC3339 timestamp и object payload.
- Supervisor валидирует каждое входящее сообщение Worker до передачи вызывающему коду.
- Проверяется generation текущего процесса и строго монотонный inbound sequence.
- Некорректное сообщение, stale generation или replay/out-of-order sequence приводит к fail-closed остановке затронутого Worker; кадр не возвращается потребителю.
- При restart счётчик входящей последовательности сбрасывается вместе с новой process generation.
- Protocol payload остаётся opaque: Supervisor не декодирует BACnet/Modbus/MQTT значения.

## Тесты

Добавлены unit tests на:
- корректный v1 envelope и сохранение opaque payload;
- unknown/missing/wrongly typed fields;
- неверный contract, UUID, timestamp и payload type;
- stale generation и replayed/non-monotonic sequence.

## Проверки и ограничения

- Rust CI Linux + Windows (fmt, cargo test, clippy) ожидается.
- Локальный cargo запуск в этой сессии не выполнялся.
- Пока нет сравнения envelope scope с доверенным launch descriptor: WorkerSpec ещё не содержит полного ожидаемого scope/worker identity.
- Correlation ID не сопоставляется с outstanding request registry; authenticated READY challenge/response отсутствует.
- Durable supervisor epoch/generation, background watchdog, Core Control API и сквозная интеграция Python DriverManager не реализованы.
- Не объявлять Supervisor зелёным на основании этих unit tests.

## Acceptance status

DEV325 — следующий шаг S2 IPC contract validation. До прохождения CI и последующих handshake/fencing/API этапов промышленная готовность не заявляется.
