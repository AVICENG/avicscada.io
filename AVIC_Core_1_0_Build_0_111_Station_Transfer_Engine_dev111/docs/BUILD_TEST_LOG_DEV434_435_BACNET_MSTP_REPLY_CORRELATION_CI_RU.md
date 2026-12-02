# DEV434–DEV435 — BACnet MS/TP: корреляция ответа и CI

Дата: 2026-12-02

## DEV434 — защита корреляции ответа

Найден дефект в `AVIC_MSTP_MAC_WAIT_FOR_REPLY`: FSM принимала любой допустимый тип ответа, адресованный локальной станции, без проверки, что source MAC совпадает с адресом узла, которому был отправлен запрос.

Исправлено:
- В FSM добавлено поле `expected_reply_address`.
- При отправке unicast-запроса с ожиданием ответа FSM фиксирует ожидаемый MAC из `queued_destination_address`.
- Ответ принимается только при одновременном совпадении destination с локальной станцией, source с ожидаемым адресом и допустимого типа reply.
- Чужой/несовпадающий кадр не доставляется как ответ; применяется существующая fail-safe ветка потери токена.

Добавлен regression case: запрос направлен станции 9, кадр DATA_NOT_EXPECTING_REPLY приходит от станции 10. Ожидаемый результат — DROP_TOKEN и возврат в IDLE, без DELIVER_FRAME. Существующий положительный сценарий ответа от станции 9 сохранён.

## DEV435 — exact-head CI

Добавлен workflow `.github/workflows/bacnet-mstp-c-worker.yml`:
- Linux и Windows matrix;
- CMake configure/build;
- CTest с полным выводом ошибок;
- ASan/UBSan включены для Linux job.

## Фактическая проверка на момент коммита

- GitHub tree: 15 исходных/header файлов и CTest source files восстановлены в PR #143 из существовавших Git blobs PR #124.
- CMake target graph и пути тестов сверены по репозиторию.
- Код FSM и regression test обновлены.
- CMake configure/build/CTest на новом exact HEAD: НЕ ЗАПУЩЕНЫ / НЕ ПОДТВЕРЖДЕНЫ.
- Linux/Windows CI для DEV434–435: ОЖИДАЕТСЯ запуск после обновления PR.
- Физический UART/RS-485, DE/RE timing, Rust Serial Lease и Station Runtime ingress: НЕ РЕАЛИЗОВАНЫ / НЕ ПРИНЯТЫ.

## Архитектурный статус

C-only остаётся обязательным. C Worker не открывает COM/TTY самостоятельно: реальное владение последовательным портом должно быть передано через Rust Serial Lease. Rust Supervisor остаётся единственным владельцем process lifecycle. Worker entrypoint остаётся fail-closed и не объявляется operational.

Статус BACnet MS/TP: FSM/codec/test foundations IMPLEMENTED; exact-head build TESTED — pending; UART/RS-485 + Serial Lease + Runtime ingress — NOT IMPLEMENTED; production ACCEPTANCE — NO.

## PR review gate

PR #143 body updated with the mandatory architecture review sections and explicit SPECIFIED / IMPLEMENTED / TESTED / ACCEPTED separation. The workflow definition is present in the PR branch; GitHub will only execute a newly introduced workflow after it is available on the base branch. Therefore no run is claimed for the new BACnet MS/TP CI workflow at this point.

## DEV436 — проверка типа ответа

Дополнительно закрыт второй дефект корреляции:
- Для исходящего TEST_REQUEST ожидается TEST_RESPONSE.
- Для исходящего DATA_EXPECTING_REPLY ожидается DATA_NOT_EXPECTING_REPLY.
- REPLY_POSTPONED допускается как корректный ответ для обоих запросов.
- Ответ от правильного MAC, но с неподходящим типом, не завершает запрос и приводит к fail-safe ветке DROP_TOKEN.

Добавлен отрицательный regression case: запрос DATA_EXPECTING_REPLY к MAC 9, ответ TEST_RESPONSE от MAC 9 — отклоняется. Положительный сценарий DATA_NOT_EXPECTING_REPLY от MAC 9 остаётся.

Дополнительная статическая сверка DEV436: после замены общей функции проверки reply-type удалён ставший неиспользуемым static helper, чтобы не получить `-Wunused-function` при включённом `-Werror`. Это исправление выполнено по анализу исходника; компиляцией пока не подтверждено.
