# AVIC Core — журнал DEV298 (C Modbus)
Дата: 29.11.2026
Ветка: `drivers/modbus-device-identification-c-dev293`
Коммиты: `3749dc9ab3d85283b20ba71b6ccdc3155a229339`, `e054caf9df6c04fc978117e2fc2efbe3ad3283ca`
Статус: добавлены C Worker regression cases; результаты CI ещё не подтверждены.

## Реализовано
- Расширена интеграционная матрица Modbus Device Identification MEI 0x2B/0x0E для собранного C Worker.
- Добавлены негативные сценарии: повторяющийся Object ID в ответе устройства, не продвигающийся continuation cursor и длина объекта, выходящая за границы принятого PDU.
- Тесты запускают настоящий скомпилированный C Worker через штатный Python IPC adapter и TCP simulator; это не тесты отдельной Python-имитации драйвера.
- Исправлен импорт pytest на уровне модуля для параметризованного набора.

## Проверки
- Тесты добавлены, но в этой сессии не исполнялись: нет локального собранного C Worker и среды CMake/libmodbus.
- Требуется прогнать Linux и Windows native C CI, полный Python regression и остальные Modbus TCP/RTU тесты.
- Аппаратный Modbus TCP/RS-485 тест не проводился.

## Ограничения
- Новые сценарии покрывают три malformed MEI response cases, но не исчерпывают повреждённый MBAP, неверный Unit ID, таймаут на каждой фазе, переполнение числа страниц и RTU CRC/error cases.
- До зелёного CI и проверки реального оборудования DEV298 не считается принятым.
