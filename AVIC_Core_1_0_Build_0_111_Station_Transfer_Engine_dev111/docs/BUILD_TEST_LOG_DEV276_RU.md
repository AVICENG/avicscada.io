# DEV276 — BACnet/IP session lifecycle и reliability

Дата: 28.11.2026
База: DEV275, commit 1c91a8205481e4beb44952205a0bb18a1663189a

## Изменения

- Rust Communication Worker теперь хранит BACnet/IP clients в пределах изолированного DriverInstance вместо создания нового UDP client для каждого read request.
- Ключ сессии включает local bind endpoint и timeout; несовместимые транспортные настройки не разделяют сокет.
- STOP и SHUTDOWN освобождают BACnet и Modbus session maps.
- Ошибка BACnet transaction приводит к удалению соответствующей сессии; следующий запрос создаёт новую сессию, а не повторно использует transport после timeout/disconnect/protocol error.
- Сохранены read-only ограничения, общий IPC v1, generation/sequence fencing и единоличное владение Point Runtime на стороне Core.

## Проверки

- Предыдущий DEV275 CI: 22/22 jobs успешно завершены на commit 1c91a8205481e4beb44952205a0bb18a1663189a.
- Для DEV276 создан новый CI run после коммита; до его завершения компиляция Rust и регрессионные тесты DEV276 считаются ожидающими проверки.
- Отдельная проверка на BACnet/IP контроллере и длительный soak не выполнялись.

## Ограничения

- Это оптимизация существующего Rust BACnet read-only пути, не полноценный BACnet C Worker.
- Rust BACnet путь по-прежнему получает device snapshot (I-Am + object list/properties); адресный точечный ReadProperty/RPM polling ещё требуется реализовать.
- Steve Karg BACnet C probe не является AVIC IPC Worker. C Worker lifecycle, asynchronous discovery events, Point Runtime binding/quality integration, RPM/segmentation, reconnect tests и hardware acceptance остаются открыты.
- Нельзя заявлять промышленную готовность BACnet/IP или Controller runtime на основании этого изменения.

## Следующий этап

1. Сократить BACnet poll до нужных object/property bindings; не перечитывать полный object list на каждый цикл.
2. Зафиксировать quality mapping для status_flags, out_of_service, reliability и protocol errors.
3. Перевести BACnet C stack probe в полноценный AVIC IPC Worker по контракту v1, не удаляя текущий Rust/Python путь до parity.
4. Добавить negative, timeout, late response, malformed frame, restart/fencing и soak проверки Windows/Linux.
