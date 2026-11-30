# DEV341-B — общий Host Control framing

## Реализовано

Добавлен независимый модуль host_control_transport с общими потоковыми функциями:

- read_host_control_frame: читает 4-байтовый unsigned big-endian length prefix и UTF-8 JSON body.
- write_host_control_frame: записывает такой же prefix и исходное UTF-8 body без преобразования.
- Размер body строго ограничен диапазоном 1..65536 байт.
- Входящая длина проверяется до выделения буфера body.
- Чистое EOF до первого байта заголовка отличается от усечённого заголовка/тела.
- Невалидный UTF-8, нулевая длина и превышение лимита отклоняются.
- Чтение повторяет операцию при Interrupted; clean EOF допустим только до первого байта заголовка. При частичной ошибке записи transport обязан закрыть соединение: повтор на том же потоке нарушит границы кадров. Функции не управляют flush, таймаутами, peer identity или lifetime соединения: это ответственность transport implementation следующего этапа.

## Изоляция контрактов

C Worker IPC v1 не меняется: его framing и лимит 1 MiB остаются прежними. Host Control v1 использует отдельный модуль и лимит 64 KiB. Не добавлен TCP listener и нет fallback на loopback TCP.

## Тесты

Unit tests покрывают round-trip, big-endian prefix, fragmented stream (по одному байту), Interrupted read, short writes, чистое закрытие, truncated header/body, нулевой и oversized length, invalid UTF-8 и ограничения записи.

## Ограничения

DEV341-B — только общий bounded framing. UDS, Named Pipe, peer authentication, ACL, connection pool, deadlines, cancellation, Python client и OS service не реализованы. До их реализации Host Control IPC не готов к production и владение C Worker процессами остаётся в Python.
