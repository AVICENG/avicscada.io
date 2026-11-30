# DEV341-A — архитектура локального IPC Runtime Host

## 1. Цель и границы

Спроектировать безопасный локальный control plane между Python AVIC Core и отдельным долгоживущим Rust Runtime Host. Транспорт не должен менять контракт C Worker IPC v1 и не должен передавать Core владение процессами Worker.

DEV341-A — архитектурный этап. Listener, OS service и Python client здесь не реализуются.

## 2. Зафиксированные постулаты

1. Rust Runtime Host — отдельный долгоживущий процесс/служба, запускаемая OS Service Manager и установщиком.
2. Host не является дочерним процессом Python Core.
3. WorkerSupervisor создаётся ровно один раз в Host и остаётся у одного owner thread.
4. Transport threads не вызывают методы Supervisor напрямую: только HostControlClient -> bounded command queue.
5. Python Core reconnects к существующему Host после собственного рестарта; Core restart не перезапускает C Workers.
6. Нет loopback TCP fallback. Только локальные IPC transports.
7. Host Control API v1 и C Worker IPC v1 — два отдельных контракта, разные namespaces и схемы.
8. В первом transport release доступны только ping/list_workers/worker_status. Никаких Start/Stop/SendRequest.

## 3. Linux — Unix Domain Socket

Предлагаемая схема:
- AF_UNIX stream socket.
- Путь сокета задаётся установщиком/конфигурацией, не захардкожен в библиотеке.
- Socket располагается внутри выделенного runtime directory, принадлежащего AVIC service account.
- Runtime directory: владелец — Host service identity, права доступа — 0700.
- Socket: владелец — тот же identity, права — 0600; если понадобится отдельная группа Core, она будет явно provisioned и описана в установщике, а не расширять доступ всем пользователям.
- Peer identity проверяется через SO_PEERCRED до чтения/dispatch запроса. UID/GID должны соответствовать разрешённой service identity.
- Запрещено следовать symlink или удалять произвольный filesystem object при очистке stale socket.
- Stale socket cleanup допускается только после проверки типа объекта, owner, защищённого parent directory и подтверждения эксклюзивного Host lock/epoch.
- Не использовать глобальный umask как постоянное состояние процесса: это влияет на несвязанные файловые операции. Защита создаётся закрытым parent directory, затем права socket проверяются/устанавливаются.

## 4. Windows — Named Pipe

Предлагаемая схема:
- Local named pipe namespace, например `\\.\pipe\AVIC.RuntimeHost.v1`; имя должно быть константой контракта и иметь версию.
- Создание pipe с явным SECURITY_ATTRIBUTES и DACL.
- DACL разрешает доступ только AVIC Runtime Host service SID и явно назначенной AVIC Core service identity. Не использовать широкие ACL для Users/Everyone/Authenticated Users.
- Включить PIPE_REJECT_REMOTE_CLIENTS; удалённые SMB named-pipe подключения запрещены.
- Использовать first-instance protection при создании первой pipe instance, чтобы обнаруживать name squatting.
- После ConnectNamedPipe проверить фактическую client identity через impersonation/token inspection; гарантированно выполнить RevertToSelf во всех ветках.
- Не доверять имени процесса или PID как единственному доказательству авторизации.
- Количество pipe instances ограничено; handle lifetime и cancellation должны контролироваться Host shutdown.

DACL и проверка token identity — два слоя, а не альтернативы. Точный SID Host/Core определяется установщиком/Service Manager; не угадывать его по имени пользователя.

## 5. Framing и Host Control v1

- 4-byte unsigned big-endian length prefix.
- Body — UTF-8 JSON.
- Request body: 1..65536 bytes.
- Response body: не более 65536 bytes.
- Проверить length до allocation/read body.
- Exact schema; unknown fields и неизвестные операции отклоняются.
- Обязательная корреляция request_id.
- Ошибка parse/auth/oversize/timeout не должна завершать Host process.
- Не смешивать framing с C Worker IPC v1 и его лимитом 1 MiB.

## 6. Connection handling и backpressure

- Не создавать неограниченный thread на каждое подключение.
- Предпочтителен фиксированный worker pool для transport connections с жёстким лимитом активных соединений; точный размер закрепить в реализации после тестов нагрузки.
- На одном соединении запросы обрабатываются последовательно; параллелизм Supervisor остаётся сериализованным через bounded queue.
- Входящая очередь Supervisor — 128 запросов; enqueue неблокирующий; при перегрузке возвращается предсказуемая ошибка.
- Body лимит 64 KiB на каждый запрос; соединения, очереди и память имеют отдельные верхние границы.
- Read/write deadlines и idle timeout обязательны для защиты от slow-client/slowloris.
- Клиент отключился до ответа — обработка может завершиться, но ответный канал закрывается без блокировки owner thread.
- Запрещены unbounded buffers и неограниченный backlog.

## 7. Python Core client и восстановление

- Core получает адрес/endpoint из локальной конфигурации, не обнаруживает Host через сеть.
- Клиент проверяет contract/version и request_id.
- При отказе соединения — bounded exponential reconnect с jitter; не спамить Host.
- После reconnect выполняется ping и inventory reconciliation (read-only).
- До появления durable desired-state API Core не отправляет команды запуска/остановки.
- Core restart не создаёт новый Supervisor и не запускает повторно Workers.
- Host restart получает новый durable Supervisor epoch; старые поколения Worker должны быть fenced.

## 8. Секреты и аудит

- Не передавать пароли, лицензии, SecretStore contents, private keys или токены в диагностических запросах.
- Не логировать полный payload. Логировать operation, request_id, peer identity, результат, длительность и безопасный error code.
- Не выдавать PID, executable path, command line, pipe handles или внутренние OS handles клиенту.
- Не принимать произвольные executable paths, shell commands или driver package paths от Core.

## 9. Fault/security acceptance

Linux:
- неверный UID/GID, доступ от другого пользователя;
- symlink вместо socket, stale socket, неверный owner/mode, path replacement;
- частичный/нулевой/oversized frame, slow header/body, peer disconnect;
- заполнение connection pool и HostControl queue;
- shutdown с активными clients, повторный запуск и stale socket recovery.

Windows:
- клиент без разрешённого SID;
- подмена/занятие pipe name до старта Host;
- удалённый клиент;
- token impersonation/revert во всех ветках;
- превышение pipe instances, partial/oversized frame, slow client;
- shutdown при активных pipe handles и повторный старт.

Cross-platform:
- malformed JSON, unknown fields/operations, wrong version, request ID mismatch;
- queue full, response disconnect, Host restart, Core restart;
- отсутствие TCP listener и отсутствие влияния на C Worker IPC v1;
- долгий soak и ограниченное потребление памяти.

## 10. Этапность реализации

A. Архитектурный контракт и угрозы (этот документ).
B. Общий Host Control framing + transport abstraction и тесты.
C. Linux UDS listener с peer credentials и безопасным socket lifecycle.
D. Windows Named Pipe listener с DACL, remote rejection и client token verification.
E. Fixed connection pool, deadlines, cancellation и shutdown.
F. Python Core client, reconnect и read-only health/inventory.
G. OS service/installer integration и recovery acceptance.
H. Только после этого — отдельный design gate для Start/Stop и реальной миграции DriverManager.

## Статус

DEV341-A — design only. Ни Linux UDS, ни Windows Named Pipe пока не реализованы. До завершения этапов C-G нельзя считать локальный Host IPC готовым или начинать миграцию владения Worker-процессами.
