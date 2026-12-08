# AVIC Core — переход на Rust platform

**Статус:** миграция архитектуры. DEV111 Station Transfer — историческая спецификация, не активный исполнительный модуль.

## Целевая схема

- HTML/CSS/JavaScript Workbench обращается к защищённому API Rust Engineering Core.
- Rust Engineering Core владеет канонической инженерной моделью, validation, FBD compiler и созданием Station Artifact.
- Rust Supervisor — единственный владелец процессов C Protocol Workers.
- Rust Station Runtime исполняет FBD, Point/Signal Runtime и Command Ownership.
- C Workers выполняют только протокольный ввод/вывод и подтверждённое discovery.

## Station Transfer

Целевой workflow, состав пакета, site binding, fail-safe поведение и требования acceptance описаны в docs/STATION_TRANSFER_DEV111_RU.md. Документ является спецификацией, а не подтверждением работающего сервиса.

## Ограничения

- Не использовать прежние DEV111 команды запуска или установочные инструкции.
- Не возвращать старый runtime/API в качестве временной зависимости.
- Не объявлять сервис реализованным без исходного кода, persistence, authorization, tests и Windows/Linux acceptance.
- Не активировать драйверы и физические команды при импорте Station.
