# AVIC Core — DEV286: Modbus C-only runtime и bounded recovery

Дата: 28.11.2026  
Ветка: `drivers/modbus-c-only-recovery-dev286`  
База: DEV285 `55d91712fa764e3b7ee425dba413ce466846e5b6`

## Цель

Подтянуть Modbus TCP и Modbus RTU к единой политике AVIC: протокольный обмен выполняется native C Worker на libmodbus; Python/Rust не являются альтернативными Modbus engines. Сохранить общий Point Runtime, read-only безопасность, Windows/Linux и fail-closed поведение.

## Изменения

- Modbus TCP теперь выбирает C Worker по умолчанию, если поле `engine` отсутствует в сохранённой конфигурации.
- Явные `engine=python` и `engine=rust` отклоняются с диагностической ошибкой. Скрытого fallback нет.
- В Driver Manager каталоге для Modbus TCP и RTU публикуется только `supported_engines=["c"]`; Rust availability не рекламируется для Modbus.
- Описание Modbus TCP/RTU в каталоге и документации приведено к фактическому C-only runtime.
- Общий worker adapter распознаёт IPC reader fencing, использует ограниченное восстановление (до трёх последовательных неудачных попыток, initial delay/backoff 250/500/1000 мс) и сообщает exhaustion в diagnostics.
- Generation увеличивается до каждого нового spawn; после исчерпания попыток adapter не запускает бесконечный цикл рестартов.
- Worker остаётся read-only; никаких write-команд или автоматических повторов записи не добавлено.

## Тесты, добавленные/обновлённые

- Выбор C Worker при отсутствии `engine` в Modbus TCP config.
- Отказ от явных Python/Rust Modbus engines.
- Проверка, что каталог Modbus TCP рекламирует только C engine.
- Замена устаревшего теста, ранее разрешавшего Rust engine для Modbus.
- Проверка лимита recovery, поколений worker, fail-closed exhaustion и отсутствия четвёртого spawn.
- Существующие native C Worker тесты сохраняют проверку IPC handshake, TCP FC01/02/03/04, границ чтения, read-only запрета write, RTU config и Linux PTY FC03/CRC round-trip.

## Результаты CI

Ожидается запуск GitHub Actions для точного DEV286 HEAD. До завершения CI результаты не помечаются Passed. Отдельно должны быть зелёными Linux native C build/tests, Windows UCRT64 native C build, Linux ASan/UBSan/LeakSanitizer и полные Python regression suites на Windows/Linux.

## Известные ограничения

- Физическая приёмка TCP с реальными контроллерами и длительный сетевой soak не выполнены этим изменением.
- Linux PTY round-trip не заменяет USB-RS485/RS-485 аппаратную приёмку.
- Windows virtual COM round-trip, unplug/replug, bus contention и RTS timing на физических адаптерах остаются открытыми.
- Modbus map importer, управляемое сканирование карты регистров и field writes не реализованы; запись запрещена.
- Старые сохранённые конфигурации с явным `engine=python` или `engine=rust` потребуют изменения engine на `c`; конфигурации без engine мигрируют логически на C при построении адаптера.

## Статус

**DEV286 — кодовая реализация; CI и аппаратная приёмка ожидаются.** Зелёный промышленный статус пока не присваивается.
