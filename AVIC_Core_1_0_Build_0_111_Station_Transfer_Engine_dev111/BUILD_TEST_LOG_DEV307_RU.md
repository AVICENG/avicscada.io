# AVIC Core — журнал DEV307: IPC backpressure и bounded writer

Дата: 29.11.2026  
Ветка: `runtime/rust-supervisor-dev295`  
Статус: исходный код и регрессионные тесты добавлены; Linux/Windows CI ожидается. До завершения CI этап не считается принятым.

## Цель

Исключить блокировку управляющего потока Rust Supervisor при записи в stdin зависшего или перегруженного C Worker. Сохранить существующий wire format AVIC Driver IPC v1: 4-byte big-endian length + UTF-8 JSON body. Не переносить протокольную логику из C в Rust.

## Изменения

- stdin каждого Worker теперь принадлежит отдельному writer thread; остальные потоки не пишут непосредственно в pipe.
- Добавлена ограниченная outgoing очередь: максимум 128 сообщений.
- Добавлен отдельный лимит суммарного размера очереди и in-flight кадра: 4 MiB.
- Добавлена атомарная byte reservation, чтобы ограничение памяти не зависело только от числа сообщений.
- Отправка использует try_send: при переполнении возвращается QueueFull, ожидания свободного места в управляющем потоке нет.
- Добавлен send_frame_with_timeout и двухсекундный default timeout для send_frame.
- Кадр имеет deadline и атомарное состояние PENDING/WRITING/CANCELLED; timeout отменяет кадр, если writer ещё не начал запись. Если запись уже началась, результат считается неопределённым до завершения/ошибки pipe.
- Обычный send_frame возвращает после admission в bounded очередь, не ожидая системной записи; успешный return означает queued, а не подтверждённую доставку. send_frame_with_timeout доступен для ограниченного ожидания записи.
- Добавлены структурированные ошибки QueueFull и DeadlineExceeded.
- При штатной остановке сначала завершается дочерний процесс, затем закрывается writer channel и выполняется join writer thread.
- При рестарте ресурсы writer и IPC предыдущего поколения закрываются до создания нового процесса.
- Ошибки создания reader/drainer приводят к завершению и reap уже запущенного child.

## Новые регрессионные тесты

1. Worker fixture не читает stdin: отправка максимального IPC кадра должна вернуть DeadlineExceeded в ограниченное время, а stop должен завершить процесс и writer.
2. Заполнение byte budget: четыре кадра по 1 MiB занимают 4 MiB лимита; следующий кадр должен получить QueueFull.
3. Существующие codec, lifecycle, restart-limit и validation tests сохранены.

## Проверки

Обязательны GitHub Actions на Linux и Windows:
- cargo fmt --check;
- cargo test --all-targets;
- cargo clippy --all-targets -- -D warnings;
- полный обязательный Python и C regression matrix PR.

На момент создания журнала проверки не объявляются пройденными. Локальный Rust toolchain в текущей среде отсутствует, поэтому локальный cargo test не выполнялся.

## Ограничения, оставшиеся после DEV307

- Если ОС уже заблокировала writer thread внутри системного pipe write, deadline ограничивает ожидание вызывающего API, но не может прервать системный write сам по себе. Завершение child при stop/recovery должно освободить pipe; это поведение требует CI acceptance.
- Пока нет request/response correlation manager, end-to-end cancellation и приоритетной очереди для lifecycle-команд.
- Пока нет полноценной lifecycle state machine, heartbeat/progress watchdog, generation fencing, Windows Job Objects и Linux process-group/cgroup containment.
- Rust Supervisor пока не подключён к Python DriverManager через Named Pipe/UDS; Python launcher migration не выполнена.
- Hardware acceptance не выполнялась.

## Следующий этап

После зелёного Linux/Windows CI:
1. исправить все найденные ошибки и повторить полный matrix;
2. добавить отдельный тест, подтверждающий отсутствие зависших writer threads и child processes при stop/restart;
3. перейти к DEV308: формальная lifecycle state machine, readiness handshake и generation fencing.


## Дополнение после CI DEV307

Первый Linux/Windows CI run для коммита `d986d265685a5d4bd6d7e21ca9dd2a6de753cf61` выявил только formatting gate на `cargo fmt --check`; Rust tests и Clippy были пропущены из-за fail-fast последовательности шагов. Оба Rust jobs остановились на форматировании `rust/src/lib.rs`. Исправления rustfmt внесены отдельным коммитом `2f22a9d42d7804dad07ada0e36575f5a0a9d3884`. До повторного CI этап DEV307 не принят. Остальные завершившиеся C и Linux Python jobs этого run прошли; часть Windows Python regression jobs ещё выполнялась на момент проверки.

## Зафиксированное архитектурное требование

Добавлена спецификация `docs/architecture/AVIC_DRIVER_PLUGIN_ARCHITECTURE_RU.md`: драйверы подключаются отдельными подписанными пакетами и используют стабильные версионированные контракты без пересборки AVIC Core. В ней также зафиксированы безопасность пакетов, транзакционная активация/rollback, независимый lifecycle, fail-closed и обязательные performance measurements. Это архитектурное решение, не реализованная функциональность.


## Повторная диагностика CI 29.11.2026

Повторный run №1167 для commit `16aa9fe60bf20a7ed720364186c3634db64b89ec` подтвердил, что Windows rustfmt 1.100.1 по-прежнему отклоняет блок `match` в stdin writer (строка около 389): форматирование Linux и Windows различалось из-за отступа выражения `match` и его ветвей. Rust tests и Clippy не запускались, поскольку workflow останавливается на `cargo fmt --check`. Это не функциональная ошибка теста, но acceptance DEV307 остаётся незакрытой.

Исправление внесено commit `0c2b1c524155e4730298432b396d5c56e1da9ed5`: выражение `match item.state.compare_exchange(...)` приведено к единому каноническому виду, включая отступы ветвей и цепочки вызовов. Новый CI должен подтвердить одинаковое форматирование; до этого нельзя заявлять DEV307 принятым. В том же run завершившиеся Python 3.12 Linux и Windows jobs, BACnet C Linux/Windows build+IPC jobs, MQTT, Modbus, BACnet simulator и sanitizer jobs завершились успешно; Windows Python 3.11/3.13 jobs ещё выполнялись на момент сбора статуса.
