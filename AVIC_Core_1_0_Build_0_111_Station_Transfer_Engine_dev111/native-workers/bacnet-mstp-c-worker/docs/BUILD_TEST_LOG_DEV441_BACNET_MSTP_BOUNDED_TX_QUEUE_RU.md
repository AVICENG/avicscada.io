# DEV441 — BACnet MS/TP bounded TX queue

## Реализовано
- Добавлена фиксированная TX-очередь на 8 кадров без malloc и динамического роста.
- Payload копируется во владение очереди; caller может переиспользовать исходный буфер.
- Проверяются тип кадра, адрес назначения, broadcast restrictions, длина и указатель payload.
- Есть peek/pop, кольцевой wrap-around, reset через init и счётчики отказов full/invalid.
- Переполнение отклоняется без изменения содержимого очереди.

## Проверка
Добавлен отдельный CTest target с проверками empty, copy ownership, FIFO peek/pop, full rejection, wrap-around и broadcast validation.

## Границы
Очередь пока не связана с физическим UART/RS-485 TX scheduler и не является потокобезопасной сама по себе: её должен сериализованно обслуживать один MAC event loop. Нет подтверждения DE/RE timing, Tturnaround, Tpostdrive, реального токового цикла или Supervisor lifecycle. Worker остаётся NOT OPERATIONAL / NOT ACCEPTED. Exact-HEAD build/CTest/CI pending.
