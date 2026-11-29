# DEV293 — BACnet/IP C Worker: Who-Is / I-Am Discovery

Дата: 29.11.2026  
Ветка: `drivers/modbus-c-device-identification-dev293`  
База: DEV291 head `2166ad311700429626adfd573ecec4be008c72d7`

## Цель

Перенести реальный BACnet/IP discovery из Python wire client в C Worker, не потеряв адресную информацию и не создавая скрытый протокольный fallback.

## Изменения

- Добавлен IPC command `discover` в BACnet C Worker.
- Who-Is отправляется через Steve Karg BACnet Stack (`Send_WhoIs`).
- Вместо стандартного cache-only I-Am handler установлен bounded collector, который сохраняет:
  - Device Instance;
  - Vendor ID;
  - Max APDU;
  - segmentation;
  - фактический IPv4 и UDP source port.
- Ответы дедуплицируются по Device Instance.
- Введены ограничения: не более 128 записей, диапазон Device Instance, timeout 100–30000 ms, max_devices 1–128.
- Неверный диапазон/таймаут/лимит отклоняются до отправки Who-Is.
- В `NativeDriverWorker` добавлен `discover_devices()` с тем же IPC sequence/correlation/scope и общим process supervisor.
- Обновлён simulator integration: реальный C Worker должен получить I-Am от upstream `bacserv` (Device Instance 123), затем в той же сессии пройти ReadProperty ACK и BACnet Error.
- IPC smoke включает fail-closed проверку некорректного диапазона discovery.

## Проверки

- Изменения внесены в GitHub; локальные CMake/CTest/pytest в этой сессии не запускались.
- Требуется CI:
  - Linux и Windows UCRT64 BACnet C Worker compilation;
  - Linux IPC smoke и negative acceptance;
  - Linux integration Who-Is/I-Am + ReadProperty против `bacserv`;
  - ASan/UBSan/LeakSanitizer.
- На момент создания журнала CI для DEV293 ещё не запускался.
- Аппаратная проверка с Trend controller и другими BACnet/IP устройствами не проводилась.

## Ограничения

- Это bounded Who-Is request/response, а не постоянный discovery event stream.
- Автоматическое создание Device/Point в Network Manager ещё не подключено.
- Старый Python BACnet discovery client и прямые UI/API маршруты ещё не мигрированы; они должны быть переведены на C Worker до заявления о полном C-only discovery.
- Чтение Device Object Vendor_Name, Model_Name, Firmware_Revision и Object_List через C Worker остаётся следующим этапом.
- Не заявляется production readiness или hardware parity.

## Статус

**DEV293 — реализация внесена, приёмка ожидает CI.** До успешного полного CI и аппаратной проверки функция не считается принятой.
