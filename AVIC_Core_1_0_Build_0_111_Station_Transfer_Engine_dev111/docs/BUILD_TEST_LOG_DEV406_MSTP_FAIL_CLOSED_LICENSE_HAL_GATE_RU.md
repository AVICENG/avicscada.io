# AVIC Core — DEV406: BACnet MS/TP fail-closed и license/HAL gate

Дата: 2026-12-02  
PR: #124 (Draft)

## Итог

BACnet MS/TP остаётся отдельным C Worker target, но **не является operational**. Ветка возвращена к безопасному fail-closed состоянию после повторной сверки с DEV353/DEV355 и обязательными архитектурными воротами.

## Почему нельзя использовать upstream port как production HAL

Повторно сверены pinned Steve Karg source set и его Linux/Windows port:

- MS/TP FSM требует обслуживания с периодом 1 ms и jitter не более 5 ms; обычный IPC/config/read loop не может блокировать этот service loop.
- Штатные upstream Linux/Windows RS-485 ports имеют process-terminating error paths и собственное управление serial handle/thread.
- Это не обеспечивает требуемый AVIC lifecycle, STOP/ACK, serial lease, quarantine/reap и наблюдаемое закрытие COM/TTY.
- Для AVIC требуется собственный контролируемый RS-485 adaptation layer с bounded RX/TX, monotonic timing, контролируемым close/reopen и измерением worst-case jitter.
- `mstp.c` в закреплённом upstream commit помечен `GPL-2.0-or-later WITH GCC-exception-2.0`. До отдельного лицензионного approval запрещено включать его в распространяемый AVIC binary.

Следовательно, простое включение `BACDL_MSTP=ON`, `FetchContent` upstream stack и вызов `dlenv_init()` не является допустимой реализацией AVIC MS/TP Worker. Этот путь удалён, не принимается и не должен возвращаться без закрытия license/HAL gates.

## Изменения DEV406

- Entry point остаётся fail-closed: `--version` доступен, operational start возвращает exit code 78 с явным перечнем отсутствующих prerequisites.
- CMake больше не подтягивает и не линкует upstream BACnet Stack / platform RS-485 port.
- Сохранён самостоятельный C11 configuration validator для serial path, supported baud, station MAC, Max_Master, Max_Info_Frames и 8N1.
- Windows/Linux CI собирает конфигурационный foundation и запускает CTest, включая version probe и fail-closed entrypoint.
- Удалён ошибочный IPC acceptance script, который проверял бы только STOP без реального protocol transport и мог создать ложное впечатление operational readiness.

## Архитектурная сверка

- C Worker не открывает COM/TTY самостоятельно до Rust-owned Serial Lease.
- Rust Supervisor остаётся единственным владельцем process lifecycle, containment, STOP/ACK, watchdog и fencing.
- Serial Lease удерживается до подтверждённого OS process reap; quarantine не освобождает ресурс.
- Telemetry Data Plane должен идти напрямую в Station Runtime, не через Supervisor.
- Команды остаются только через Command Gateway; прямой write path в BACnet Worker не добавляется.
- Никакого Python fallback, Worker WAL/spool или самостоятельного process restart.

## Статус готовности

| Область | Статус |
|---|---|
| Отдельный C Worker target / version probe | IMPLEMENTED |
| MS/TP config validation / 8N1 constraints | IMPLEMENTED |
| Linux/Windows config foundation CI | PENDING exact-head |
| Approved FSM source/license | BLOCKED |
| AVIC-owned RS-485 HAL | NOT IMPLEMENTED |
| 1 ms service loop / worst-case jitter <= 5 ms evidence | NOT IMPLEMENTED |
| Token state machine + APDU ReadProperty | NOT IMPLEMENTED |
| Rust Serial Lease handoff / process lifecycle integration | NOT IMPLEMENTED |
| Direct Worker Data Plane v1 transport and payload codec | NOT IMPLEMENTED |
| Physical RS-485 hardware / unplug-replug / bus contention / soak | NOT TESTED |
| Operational acceptance | NOT ACCEPTED |

## Следующие обязательные шаги

1. Закрыть лицензионный вопрос по FSM либо выбрать юридически разрешённый source.
2. Реализовать собственные Linux tty и Windows COM RS-485 adaptation layers; serial handle ownership должен быть согласован с Rust Supervisor lease.
3. Реализовать отдельный monotonic MS/TP service loop, измерить jitter под CPU/IPC нагрузкой и доказать bounded shutdown.
4. Интегрировать разрешённую FSM/APDU path без upstream process/thread lifecycle.
5. Добавить реальные token/CRC/frame/timeout/reconnect/fault tests, затем Rust lifecycle + serial lease + direct Station Runtime Data Plane.
6. Провести физическую RS-485 приёмку и длительный soak.

DEV406 не повышает BACnet MS/TP до operational. Он закрывает небезопасный путь интеграции и сохраняет fail-closed поведение до выполнения обязательных ворот.

## Дополнение DEV406 — проверка удалённого master MAC

После fail-closed сверки усилен только независимый C11 configuration foundation:

- `avic_mstp_config` явно содержит `remote_station_mac`; проверка удалённого master MAC выполняется тем же validator, что и локальный MAC.
- Для master role удалённый MAC выше `Max_Master` отклоняется отдельным статусом `remote_station_above_max_master`.
- Добавлены граничные проверки: remote MAC равен Max_Master (accept), выше Max_Master (reject), нижняя граница 0 (accept).
- Изменение не включает upstream FSM, не открывает COM/TTY и не меняет fail-closed entrypoint.
- Конфигурационные тесты остаются единственной проверяемой областью MS/TP на этом этапе; это не operational protocol acceptance.
