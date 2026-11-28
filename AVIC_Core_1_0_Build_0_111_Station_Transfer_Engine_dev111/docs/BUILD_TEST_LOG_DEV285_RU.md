# DEV285 — BACnet C Worker: bounded restart и generation fencing

Дата: 28.11.2026  
Ветка: `drivers/bacnet-c-worker-recovery-dev285`  
База: DEV284 (`fb77624d3b6d9ab4fd66448b4c4b3044083022ad`)

## Что реализовано

1. BACnet adapter сохраняет конфигурацию каждого Worker отдельно от процесса.
2. При ошибке IPC выполняется проверка diagnostics:
   - BACnet Error/Abort/Reject и обычный protocol timeout не приводят к перезапуску живого процесса;
   - перезапуск разрешён только если процесс завершён или IPC reader fenced.
3. Реализован bounded restart:
   - не более 3 последовательных restart attempts;
   - exponential backoff 250 / 500 / 1000 ms;
   - один повтор только для ReadProperty после успешного перезапуска;
   - запись запрещена и никогда автоматически не повторяется.
4. При каждой попытке restart generation увеличивается до запуска нового процесса. Новый Worker получает новый worker_id через supervisor и новое generation; поздние ответы старого процесса не принимаются.
5. Добавлены diagnostics `worker_generations` и `restart_attempts`.
6. Добавлен regression test: имитация смерти процесса, закрытие старого Worker, новый Worker с generation 8 и успешное повторное чтение.

## Безопасность повторов

Повторяется только ReadProperty, который является операцией чтения. BACnet C Worker остаётся read-only. Если перезапуск или повтор чтения не удался, точка получает BAD_COMMUNICATION; бесконечный restart loop не допускается.

## Проверки и статус

- Код и тесты записаны в GitHub.
- Локальный запуск в этой сессии не выполнялся.
- CI для DEV285 ещё не завершён/не подтверждён.
- Не считать restart/recovery принятым до Linux/Windows CI и sanitizer acceptance.
- Физический BACnet контроллер и длительный сетевой soak остаются открытыми.

## Следующий этап

- Подтвердить DEV284 негативные IPC сценарии на Linux, Windows UCRT64 и ASan/UBSan/LSan.
- Проверить restart/backoff/fencing на реальном subprocess, включая повторяющиеся падения и неуспешный spawn.
- Добавить RPM (ReadPropertyMultiple) только после базовой приёмки и с корректной обработкой segmentation/response limits.
- Затем переходить к BACnet discovery/event stream отдельно от polling.
