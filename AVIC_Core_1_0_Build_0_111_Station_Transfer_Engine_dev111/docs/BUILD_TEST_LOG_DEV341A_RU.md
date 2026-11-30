# DEV341-A — журнал архитектуры локального IPC Runtime Host

## Результат
- Зафиксирована отдельная долгоживущая служба Rust Runtime Host, независимая от Python Core.
- Linux: Unix Domain Socket в защищённом runtime directory, peer credentials через SO_PEERCRED, безопасная очистка stale socket.
- Windows: Named Pipe с явным DACL, запретом remote clients, first-instance protection и проверкой client token identity.
- Зафиксирован отдельный Host Control v1 framing: 4-byte big-endian length, UTF-8 JSON, 64 KiB max.
- Определены fixed connection pool, queue backpressure, read/write deadlines и bounded memory.
- Описано восстановление после рестарта Core/Host, durable epoch/fencing.
- Сформирован список security/fault acceptance тестов и этапность B-H.

## Не реализовано
- Никаких listener/transport endpoints.
- Нет Windows/Linux service daemon или installer integration.
- Нет Python client.
- Нет Start/Stop и нет ownership migration.
- Нет production acceptance.

## Статус
DEV341-A — архитектурный документ. Реализация начнётся только после прохождения DEV340-D CI и ревью API/transport boundaries.
