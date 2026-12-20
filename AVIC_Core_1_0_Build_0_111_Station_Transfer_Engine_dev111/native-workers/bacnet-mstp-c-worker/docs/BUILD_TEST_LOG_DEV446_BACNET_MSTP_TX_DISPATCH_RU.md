# DEV446 — транзакционная связка TX queue ↔ MAC FSM

## Реализовано
- mstp_tx_dispatch получает head очереди через peek, переносит его metadata в локальную копию FSM input и выполняет один FSM step.
- При SEND_QUEUED_FRAME сохраняются snapshot FSM и точная копия head item; очередь не удаляется.
- complete_sent() удаляет head только после подтверждения полного физического кадра от UART HAL.
- rollback_not_sent() восстанавливает snapshot FSM только при подтверждённом отказе до передачи первого байта; очередь остаётся неизменной.
- Пока транзакция pending, повторный prepare блокируется.
- Перед commit проверяется, что head очереди всё ещё совпадает с зарезервированным item.

## Проверки
Добавлен отдельный CTest для получения TOKEN, подготовки DATA_EXPECTING_REPLY, сохранения элемента до передачи, блокировки повторного prepare, rollback при гарантированном zero-byte failure, повторной подготовки, commit после полного send и защиты от повторного commit.

## Граница физического TX
complete_sent() вызывается только после подтверждения HAL о передаче всего кадра и требуемом физическом drain/turnaround. При частичной или неопределённой передаче нельзя вызывать rollback_not_sent() и нельзя слепо повторять кадр: транзакция остаётся pending, Worker должен перейти в fail-closed recovery до синхронизации шины.

Модуль рассчитан на один сериализованный MAC event loop; он не потокобезопасен и не заменяет UART/RS-485 HAL, DE/RE timing, Rust Serial Lease или Supervisor lifecycle.

## Статус
Это FSM/queue transaction seam, не физический токовый цикл. До CI exact HEAD, интеграции реального HAL и аппаратной проверки Worker остаётся NOT OPERATIONAL / NOT ACCEPTED.
