# AVIC Supervisor — READY handshake и доверенная идентичность Worker

Дата: 29.11.2026

## Зачем

Процесс, который просто существует в ОС, не считается готовым Worker. Состояние `Starting` должно сохраняться до получения валидного ответа `ready`, связанного с первым `initialize` и проверенного по доверенному launch descriptor.

## Контракт DEV332

Первый запрос IPC v1 по-прежнему обязан быть `initialize` с sequence=1. Supervisor запоминает его `message_id`. Worker обязан ответить envelope с:
- kind = `ready`;
- correlation_id = message_id первого initialize;
- точными installation/project/station/driver-instance/worker IDs;
- активным generation;
- монотонным входящим sequence.

Payload READY имеет строго четыре поля:
- `driver_id`;
- `package_version`;
- `ipc_contract_version`;
- `capabilities` — уникальный массив строк 1..128 элементов.

Неизвестные поля, дубликаты capabilities, пустые/слишком длинные значения, неверная корреляция, повторный READY или прикладной трафик до READY отвергаются.

## Модель доверия

- Supervisor проверяет SHA-256 executable до запуска по trusted launch descriptor.
- Worker ID и installation/project/station/driver scope проверяются по envelope против неизменяемого launch scope.
- READY допускается только в ответ на коррелированный initial initialize.
- Worker сообщает версию пакета, driver ID, IPC contract version и capabilities.
- Package/executable hashes не принимаются из self-reported payload. Их источником остаётся доверенный descriptor; package hash должен поступать из проверенного/подписанного каталога пакетов.
- IPC использует унаследованные приватные stdin/stdout pipes процесса, а не открытый TCP endpoint. Это привязка к процессу и scope, но не замена проверке подписи пакета и ACL.

## Поведение при отказе

- Несовпадение identity/capabilities или нарушение READY handshake приводит к process-tree termination и состоянию `Quarantined`.
- Quarantined Worker не перезапускается автоматически.
- До READY Supervisor сообщает `Starting`, а не `Running/Ready`.
- Только валидный READY переводит lifecycle в `Ready`.

## Область и ограничения DEV332

В этом PR реализована Rust-сторона строгой проверки READY, корреляции, scope/generation, quarantine и статуса Starting/Ready. Существующие C BACnet/Modbus/MQTT workers пока отвечают старым kind `initialized`; они не будут признаны Ready до отдельной миграции их handshake на новый payload. Это намеренный fail-closed переход, а не скрытая совместимость.

Также ещё не реализованы:
- автоматическая повторная отправка initialize и восстановление конфигурации после рестарта;
- startup deadline и heartbeat/lease;
- подпись package manifest и Windows ACL;
- независимый daemon/service loop и защищённый Control API.

## Следующий этап

DEV333: обновить BACnet, Modbus и MQTT C Workers на READY v1; затем связать их с DriverManager и безопасным reinitialize/configure/start после восстановления. Не повторять старые control-команды и не публиковать stale GOOD.
