# DEV330 — durable Supervisor epoch и эксклюзивное владение

Дата: 29.11.2026  
Ветка: `runtime/supervisor-durable-epoch-dev330`  
Статус: исправление Clippy внесено; повторный CI ожидается.

## Цель

Закрыть повторное использование поколения Worker после перезапуска самого Supervisor и исключить два одновременно работающих Supervisor, владеющих одной установкой и запускающих дублирующие Worker.

## Изменения

- Добавлен `SupervisorEpochLock` с OS-level exclusive file lock на state directory.
- Второй Supervisor, открывающий ту же state directory, получает отказ до регистрации/запуска Worker.
- Эпоха Supervisor хранится в append-only `supervisor-epoch.log`; новая эпоха синхронизируется на диск до запуска Worker.
- Журнал устойчив к неполной последней строке: она отделяется перед следующей записью, предыдущая валидная эпоха сохраняется.
- На Unix state directory создаётся/защищается правами 0700, lock и epoch journal — 0600.
- Generation envelope формируется как `(supervisor_epoch << 32) | worker_counter`; restart увеличивает младший счётчик, не переходя в чужую эпоху.
- При исчерпании младшего 32-битного счётчика generation не переходит в следующую эпоху автоматически, а fail-closed.
- Добавлен `WorkerSupervisor::new_with_state_dir`; lock удерживается весь срок жизни объекта.
- `WorkerSupervisor::new()` и `Default` оставлены только как ephemeral/test constructors и явно документированы как неподходящие для production host.
- Исправлен Clippy `new_without_default`: `Default` делегирует только в ephemeral `new()` и не обходит обязательный production путь `new_with_state_dir`.
- Добавлен тест: параллельный владелец отклоняется, после завершения первого Supervisor новая эпоха и generation строго больше прежних.

## Проверки

- Первичный Rust Supervisor CI: rustfmt PASS; тесты PASS (Linux 33 passed / 2 ignored; Windows 36 passed / 2 ignored); Clippy FAIL на обоих платформах из-за отсутствующего `Default`.
- Исправление внесено отдельным commit `35a6f99e3cb8dd131ebe1461931ea1b23ba1f619`; повторный CI должен подтвердить исправление.
- Полная AVIC Core CI ожидается отдельно.
- Локальный cargo запуск в этой сессии не выполнялся.

## Ограничения

- На Unix применяются строгие права каталога/файлов. Windows ACL state directory пока наследуется от родительского каталога; установку и проверку явной защищённой ACL необходимо включить в Windows Service/installer acceptance.
- File lock рассчитан на локальную installation state directory, не на сетевые файловые системы.
- Это library-level primitive. Независимый Supervisor daemon/service ещё не реализован, и текущий Python DriverManager его не использует.
- Authenticated READY, watchdog, Core Control API, migration и end-to-end acceptance остаются обязательными.
- До этого этапа нельзя заявлять зелёную/production готовность.

## Решение

DEV330 добавляет durable epoch и единоличное владение state directory. Production readiness не объявляется до Windows ACL, daemon/service и полного E2E acceptance.
