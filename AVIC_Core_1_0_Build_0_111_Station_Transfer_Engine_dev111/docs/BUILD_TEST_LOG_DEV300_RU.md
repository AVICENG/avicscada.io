# AVIC Core 1.0 — журнал DEV300
Дата: 29.11.2026
Ветка: `drivers/bacnet-network-discovery-dev300`
Статус: реализация первичного BACnet Discovery через отдельный C Worker добавлена; CI, simulator и hardware acceptance ожидаются.

## Цель
Убрать Python BACnet protocol client из пути первичного Discovery без потери пользовательского API и без зависимости от уже импортированных устройств.

## Реализовано
- Добавлен `BacnetCWorkerDiscovery`: отдельный network-scoped one-shot worker, запускаемый по явному запросу инженера.
- Первичный Who-Is больше не зависит от наличия активного per-device C Worker. Это устраняет блокирующее ограничение `BacnetCWorkerPointAdapter.discover()`, который использовал первый существующий device worker.
- Worker получает отдельный ephemeral local UDP port, чтобы не занимать BACnet/IP порт 47808 и не конфликтовать с другим экземпляром AVIC.
- В C Worker добавлена поддержка пары `interface_name/interface_ipv4`; Linux получает имя интерфейса, Windows — выбранный IPv4 адрес через стандартную переменную Steve Karg `BACNET_IFACE`.
- C Worker продолжает ограничивать timeout и max_results, использует read-only Who-Is/I-Am и не добавляет write команды.
- Путь к native executable задаётся администратором через `AVIC_BACNET_C_WORKER`; если переменная задана неверно, приложение не стартует, а если не задана — Discovery завершается fail-closed без Python fallback.
- DriverManager предоставляет публичный fail-closed метод `discover_bacnet_network`. Если C executable не зарегистрирован, Python protocol fallback не запускается.
- API `POST /api/network/bacnet/discover` переведён на новый C Worker путь. Формат основных полей ответа сохранён; добавлен флаг конфликта Device Instance.
- Сохранены DiscoveryHistory, выбранный интерфейс, MAC, subnet и общий DeviceIdentityResolver. Vendor ID 91 разрешается в Trend Control Systems; неизвестный Vendor ID остаётся UNKNOWN, модель не угадывается.
- Добавлены unit tests для standalone запуска, диапазонов, лимитов, identity enrichment и гарантированного закрытия worker.

## Проверки и статус
- Изменения зафиксированы в Git; локальная сборка C и запуск pytest в этой сессии не выполнялись.
- Ожидаются GitHub Actions: Python regression, BACnet C Worker Linux/Windows build, IPC tests, simulator integration и sanitizer jobs.
- Не объявлять DEV300 пройденным до зелёного CI и проверки реального BACnet контроллера.

## Известные ограничения / следующие действия
- `POST /api/network/bacnet/inspect` пока остаётся на Python BACnet client и требует отдельного C-backed inspection path.
- Отдельные существующие маршруты чтения значений и тесты могут всё ещё использовать Python BACnet client. Удалять `BacnetIpClient` и Python BACnet tests до миграции всех потребителей нельзя.
- Проверить реальное связывание `BACNET_IFACE` в Windows и Linux на нескольких NIC и проверить, что ephemeral port получает I-Am ответы в реальной сети.
- Проверить конфликт Device Instance: неоднозначный endpoint должен быть виден в Discovery, но не должен допускаться к ReadProperty / импорту без явного разрешения конфликта.
- Следующий шаг: C-backed one-shot device inspection (Device Object properties + bounded Object_List pagination), затем миграция оставшихся Python protocol execution paths и только после этого их удаление.
