# BACnet MS/TP — первичный аудит лицензий upstream

Дата: 2026-12-02

## Зафиксированная зависимость

- Репозиторий: `bacnet-stack/bacnet-stack`
- Commit: `45f9831996f1a17504a790da91a4113f2974595c`
- Ветка MS/TP использует отдельный CMake target и включает только `BACDL_MSTP=ON`; `BACDL_BIP=OFF`.
- BACnet/IP остаётся отдельным target с `BACDL_BIP=ON` и `BACDL_MSTP=OFF`.

## Проверенные лицензионные маркеры

В upstream `license/readme.txt` указано:
- ядро BACnet Stack использует GPL with exception;
- распространяемые изменения core code должны быть доступны в соответствии с GPL section 3;
- библиотека может быть связана с proprietary code без превращения proprietary code в GPL.

Проверены заголовки отдельных файлов на закреплённом commit:
- `src/bacnet/datalink/mstp.c`: `GPL-2.0-or-later WITH GCC-exception-2.0`;
- `ports/linux/rs485.c`: `GPL-2.0-or-later WITH GCC-exception-2.0`;
- `ports/linux/dlmstp.c`: `GPL-2.0-or-later WITH GCC-exception-2.0`;
- `ports/win32/rs485.c`: `GPL-2.0-or-later WITH GCC-exception-2.0`;
- `src/bacnet/datalink/dlmstp.h`, `src/bacnet/datalink/mstp.h` и `ports/win32/dlmstp.c`: `MIT`.

Это первичная проверка, а не окончательное юридическое заключение.

## Обязательные условия до выпуска

1. Сохранить точный upstream commit и лицензионные тексты в SBOM/third-party notices.
2. Выполнить inventory всех исходных файлов, реально включаемых CMake target на Windows и Linux; проверка нескольких файлов не заменяет полный inventory.
3. Зафиксировать любые изменения GPL-with-exception core/port files и подготовить соответствующие исходники при распространении согласно upstream license.
4. Проверить статическую/динамическую компоновку и комплект поставки для Windows/Linux.
5. Не переносить upstream GPL-with-exception код в proprietary файлы AVIC без отдельной проверки; держать границу зависимости явной.

## Техническое ограничение UART

Документация `src/bacnet/datalink/mstp.c` описывает UART с 8 data bits, 1 stop bit и no parity. Поэтому AVIC MS/TP config validator принимает только 8N1. Нельзя разрешать E/O parity или 2 stop bits, пока используемый стек и физический профиль этого не поддерживают.

## Статус

- Upstream source pinned: **IMPLEMENTED**.
- Раздельная MS/TP сборочная конфигурация: **IMPLEMENTED; CI pending**.
- Полный лицензионный inventory/SBOM и release compliance: **NOT ACCEPTED**.
- Реальный MS/TP datalink lifecycle, token state machine + serial HAL integration, Supervisor lifecycle/IPC, Station Runtime ingress и hardware acceptance: **NOT IMPLEMENTED / NOT ACCEPTED**.
- Ни одна из этих отметок не означает operational readiness.
