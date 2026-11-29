# AVIC Core 1.0 — DEV293: Modbus C Worker Device Identification

Дата: 29.11.2026

## Цель

Добавить read-only чтение идентификационных объектов Modbus по MEI Type 14 (функция 0x2B/0x0E) в существующий C Worker для Modbus TCP и RTU. Не создавать Python/Rust протокольный fallback.

## Изменения

- Добавлена IPC-команда `read_device_identification` в C Worker.
- Добавлен API `NativeDriverWorker.read_device_identification()`.
- Добавлен метод `NativeWorkerPointAdapter.read_device_identification()` с проверкой read code и RTU Unit ID allowlist.
- Поддержаны Basic (1), Regular (2) и Extended (3) read codes.
- Добавлен разбор страниц ответа с ограничением 16 страниц и 128 объектов, проверками дубликатов, печатного ASCII, границ буфера, continuation cursor и соответствия Unit ID.
- Для TCP читается полный MBAP ADU с проверкой Protocol ID и transaction ID (raw-запрос libmodbus использует TID=0).
- Для RTU читается полный переменный ответ, включая object tuples и CRC16; exception ADU имеет отдельный ограниченный разбор.
- Первый реальный PTY прогон выявил `ENOTSOCK`: RTU serial descriptor ошибочно читался через `recv()`. Исправлено: TCP остаётся на `recv()`, RTU использует serial `read()` с тем же абсолютным deadline; Windows RTU использует `_get_osfhandle`/`ReadFile` с ограниченными COM timeouts.
- На весь ADU устанавливается единый monotonic deadline, который не сбрасывается при чтении очередного фрагмента.
- Исправлена область видимости `conformity`, ранее использовавшаяся при сборке результата за пределами цикла.
- Стандартный `modbus_receive_confirmation()` не используется для MEI: его generic confirmation parser трактует байт MEI Type как обычный byte count и не гарантирует полный разбор variable-length object list.
- Все операции остаются read-only. Команды записи не добавлялись.

## Тесты

Добавлены интеграционные тесты настоящего скомпилированного C Worker против локального Modbus TCP simulator: Basic ID с тремя объектами, многостраничный ответ с continuation cursor и exception response. Добавлен отдельный Linux PTY test для Modbus RTU MEI с проверкой запроса, CRC16 и трёх идентификационных объектов. Тест запускается в уже существующих Linux, Windows UCRT64 и ASan/UBSan/LSan native jobs через `AVIC_C_MODBUS_WORKER`.

**Результаты исполнения пока не получены.** В этой сессии локальные CMake/pytest не запускались. После открытия Draft PR ожидается полный GitHub Actions workflow. До результата CI нельзя считать реализацию принятой.

## Известные ограничения / дальнейшая проверка

- Нет аппаратного теста с реальным Modbus TCP устройством или RS-485 шлюзом.
- Добавлен MEI RTU PTY test; первый прогон поймал и локализовал ошибку транспорта `ENOTSOCK`, исправление внесено и ожидает повторного Linux CI. Затем требуется физический RS-485 тест.
- Остаются negative tests: wrong Unit ID, truncated MBAP/RTU frame, malformed object length, duplicate IDs, invalid continuation cursor, timeout и превышение лимита страниц.
- Проверить end-to-end подключение результата к общему Manufacturer/Model Identity Resolver. В DEV293 пока возвращаются сырые подтверждённые object IDs/values; неизвестные значения не угадываются.
- Проверить единый deadline при частичном/медленном поступлении ответа ; RTU PTY MEI simulator добавлен, его исполнение ожидает CI.
- Discovery и существующие UI/API маршруты пока не переведены на новый метод; это отдельный этап интеграции.
- CI green не заменяет полевую приёмку.

## Статус

**DEV293 — IN PROGRESS / NOT ACCEPTED.** Реализован первый проход C IPC/API и полный frame parser. Приёмка зависит от компиляции Linux/Windows, интеграционных и sanitizer тестов, negative tests и проверки с реальным устройством.


## Дополнение DEV293 — исправление Windows link

- CI run `46239014034` подтвердил Linux BACnet C Worker build, BACnet sanitizers и большинство общих jobs, но job `C libmodbus Worker / Windows UCRT64` завершился ошибкой линковки: undefined reference к Winsock `select` и `recv`.
- Причина: после добавления собственного TCP receive/deadline пути Windows target не линковался с системной библиотекой Winsock.
- В `native-workers/c-worker/CMakeLists.txt` добавлена явная зависимость `ws2_32` для Windows рядом с `Rpcrt4`.
- Исправление отправлено в ветку DEV293. Требуется новый полный Windows/Linux CI; успешной повторной линковки пока не заявляем.


## DEV314 — повторная приёмка MEI после RTU transport fix

Дата: 29.11.2026

### Повторная проверка исходного кода

Проверены ветви TCP и RTU в `receive_mei_response()` и `handle_device_identification()`:
- TCP: полный MBAP header, Protocol ID=0, Transaction ID=0 для raw-запроса libmodbus, проверка границ длины и чтение остатка PDU.
- RTU: чтение через serial descriptor (не socket recv), отдельный разбор exception response, переменная длина MEI object list и CRC16.
- Общие ограничения: endpoint/serial configuration привязаны к конфигурации Worker; Unit ID для RTU проверяется allowlist; read code ограничен 1..3; continuation ограничен 16 страницами/128 объектами; duplicate object ID, непечатные строки, truncated values и non-advancing cursor отклоняются.
- Записи Modbus не добавлялись.

### Обязательная CI приёмка

1. Linux и Windows UCRT64: строгая компиляция C Worker с warnings-as-errors.
2. Linux/Windows Python regression и C IPC.
3. TCP MEI Basic Identification и многостраничный continuation.
4. TCP exception response и malformed/truncated MBAP/MEI.
5. Linux PTY RTU MEI: корректный CRC, Unit ID, переменные object tuples и timeout.
6. RTU Unit ID allowlist, несколько Unit ID на одной serial session, duplicate allowlist rejection.
7. ASan/UBSan/LSan без ошибок.
8. После CI — физическое устройство/RS-485 шлюз; симулятор не заменяет аппаратную приёмку.

### Замечания аудита

- Проверка исходного кода не заменяет исполнения тестов. Предыдущий CI для HEAD DEV293 был отменён; актуальный запуск необходим.
- В TCP MEI тесте transaction ID фиксирован на 0, что соответствует текущему использованию `modbus_send_raw_request()`; если libmodbus будет заменён или изменит стратегию TID, контракт и тесты нужно обновить совместно.
- Device Identification возвращает сырые подтверждённые object_id/value. Manufacturer/Model Resolver и Discovery integration остаются отдельной незавершённой задачей; никаких предположений о производителе/модели не делать.

### Статус

DEV293 остаётся IN PROGRESS / NOT ACCEPTED до полного зелёного CI и аппаратной проверки.
