# DEV332 — строгий READY handshake и quarantine

Дата: 29.11.2026  
Ветка: `runtime/supervisor-ready-handshake-dev332`  
Статус: Rust Supervisor CI PASS Linux/Windows; полная AVIC Core CI отдельно ожидается.

## Проверка коллизий перед началом

- PR #45 DEV330 основан на DEV329.
- PR #46 DEV331 основан на DEV330.
- DEV332 основан на DEV331; общие изменения `lib.rs` идут по последовательной цепочке, а не параллельными конфликтующими ветками.
- После актуализации журнала DEV330 его commit включён двухродительским merge-коммитом `8cbbcac2bc20740d81fcf457de3cba39c279e6fa` в ветку DEV331. Сравнение DEV330 → DEV331: ahead 16 / behind 0; GitHub mergeable=true.
- DEV332 ответвлён от актуального DEV331; сравнение DEV331 → DEV332: ahead 5 / behind 0; четыре изменённых файла, все в пределах handshake contract/runtime/docs.
- PR #38 SNMP design и PR #39 KNX/XKNX audit — независимые соседние ветки от DEV295; они не входят в Supervisor stack и не должны сливаться в него случайно.
- Все PR #37–#46 остаются открытыми; объединять цепочку следует снизу вверх с проверкой CI каждого звена.

## Изменения DEV332

- Добавлен строгий `WorkerReady` payload parser: ровно четыре поля, ограниченный массив capabilities, запрет дубликатов и неизвестных полей.
- WorkerSpec теперь содержит доверенную ожидаемую идентичность.
- READY должен быть связан с message_id первого initialize.
- Проверяются driver ID, package version, IPC contract version и полный набор capabilities.
- Worker ID и scope проверяются envelope; executable SHA-256 проверяется Supervisor до spawn и сверяется с trusted identity.
- Hashes не принимаются как самоотчёт Worker.
- До валидного READY процесс остаётся в `Starting`; после READY — `Ready`.
- При неверной identity, корреляции или трафике до READY Worker завершается и переводится в `Quarantined`; автоматический retry для него не выполняется.
- Добавлены тесты корректного READY, identity mismatch/quarantine и строгой схемы payload.

## Проверки

- Первый Rust CI run #70 выявил только rustfmt diff; форматирование исправлено.
- Повторный Rust Supervisor CI для актуального head `4f443ff466c7a8f26461b9b2dd0f1ce2eaa199f4` — run ID `46294809165`, ожидается на Linux и Windows.
- Полная AVIC Core CI run ID `46294809151` ожидается отдельно.
- Полная AVIC Core CI проверяется отдельно.
- Локальный cargo запуск в этой сессии не выполнялся.

## Ограничения

- C BACnet/Modbus/MQTT workers пока отправляют старый `initialized` и не пройдут новый READY handshake; миграция их ответов вынесена в DEV333.
- Автоматическая повторная отправка initialize и восстановление конфигурации после restart ещё не реализованы.
- Startup deadline, heartbeat/lease, Windows Service/systemd, Control API и production E2E ещё не готовы.
- Нельзя считать процесс готовым только по факту spawn или наличию PID.

## Решение

DEV332 закрывает критическую коллизию «процесс запущен = Worker готов». Готовность теперь должна быть доказана correlated READY, а несоответствие идентичности приводит к quarantine.
