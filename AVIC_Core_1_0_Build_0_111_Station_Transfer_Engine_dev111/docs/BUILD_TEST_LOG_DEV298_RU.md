# AVIC Core — журнал DEV298 (C BACnet)
Дата: 29.11.2026
Ветка: drivers/bacnet-c-whois-discovery-dev294
Коммит: 10af30988cd1c091cbb9640dac392b2e4fdc78a5
Статус: исправлено поведение при конфликтующем BACnet Device Instance; CI и simulator regression ожидаются.

## Реализовано
- В I-Am discovery callback обнаруживался конфликт: два разных IP:port сообщают один Device Instance.
- Ранее запись о конфликте добавлялась в discovery result, но затем address_add_binding() мог перезаписать адрес привязки на конкурирующий endpoint.
- Теперь конфликтный endpoint остаётся видимым в discovery с duplicate_device_instance=true, но не перезаписывает текущую BACnet address binding.
- Повторный I-Am от того же endpoint по-прежнему не создаёт дубликат.
- Это fail-safe изменение: конфликт идентификатора не должен автоматически менять маршрут ReadProperty.

## Проверки
- Изменён C BACnet Worker native-workers/bacnet-c-worker/src/main.c.
- Сборка и simulator integration в этой сессии не запускались.
- Требуется добавить/прогнать сценарий двух BACnet/IP simulator endpoints с одинаковым Device Instance, проверить сохранение первого binding и наличие conflict flag.
- Требуются Linux + Windows native C CI и аппаратная проверка на реальных BACnet/IP устройствах.

## Ограничения
- Старый binding первого endpoint остаётся в BACnet stack cache; конфликт должен считаться оператором неразрешённым, а чтение по неоднозначному Device Instance должно быть дополнительно заблокировано на уровне adapter/Core.
- Полная защита от нескольких конфликтующих устройств и автоматическая очистка stale binding ещё не реализованы.
- DEV298 не является подтверждением готовности BACnet драйвера к эксплуатации.
