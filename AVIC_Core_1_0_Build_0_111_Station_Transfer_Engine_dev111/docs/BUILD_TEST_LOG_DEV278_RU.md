# AVIC Core — журнал сборки DEV278

Дата: 28.11.2026  
Ветка: `drivers/bacnet-ip-c-worker-dev278`  
PR: https://github.com/AVICENG/avicscada.io/pull/13  
База: DEV277 `a8ded97e218d6862be49830eedd9571b0cbac798`  
HEAD на момент открытия PR: `51cedbf61695a10a63bead60f020bdcd624371e9`

## Цель DEV278

Усилить проверку памяти нативного BACnet C стека до начала интеграции полного IPC Worker. Одновременно зафиксировать поэтапную спецификацию BACnet C Worker, чтобы не подменить реальную интеграцию диагностическим probe.

## Изменения

1. В `rust/avic-communication-engine/bacnet-stack-probe/CMakeLists.txt` добавлен `AVIC_ENABLE_SANITIZERS=ON` для GCC/Clang. ASan/UBSan применяются к AVIC probe; compile instrumentation также включается для target `bacnet-stack`, если upstream target доступен.
2. В `.github/workflows/avic-core-ci.yml` добавлена Linux job `BACnet Stack C probe / ASan + UBSan + LeakSanitizer`.
3. Sanitizer job повторяет codec CTest и интеграцию ReadProperty ACK/Error с upstream `bacserv` под ASan/UBSan/LeakSanitizer.
4. Добавлен `docs/architecture/BACNET_C_WORKER_IMPLEMENTATION_PLAN_RU.md` с тремя этапами: IPC + typed ReadProperty; discovery + point polling; memory-safety/scale/soak/hardware.
5. В архитектурном completion plan записано: DEV276 — 22/22 CI jobs success; Modbus ASan/UBSan/LeakSanitizer job DEV277 — success.

## Проверка и статус

- DEV276 run `46167566556`: completed / success, 22 из 22 jobs.
- DEV277 run `46169356314`: Modbus ASan/UBSan/LeakSanitizer job `141055964334` — completed / success. На момент записи полного workflow ещё ожидали три Windows Python jobs.
- DEV278 run `46170452925`: queued на момент записи. Результат не объявляется до completed / success.
- Локальная сборка DEV278 не выполнялась в этом цикле; подтверждение ожидается от GitHub CI.
- PR #13 оставлен Draft.

## Что НЕ реализовано этим build

- BACnet C IPC Worker отсутствует.
- Нет интеграции BACnet engine=c в Driver Manager.
- Нет типизированного ReadProperty в AVIC Point Runtime через C Worker.
- Нет асинхронного Discovery Event Stream.
- Нет RPM/segmentation parity, Windows sanitizer gate, fuzzing, ARM64, soak и аппаратной приёмки.
- Старые Python/Rust BACnet реализации не удалялись и не переключались по умолчанию.

## Следующий обязательный этап

DEV278-A: отдельный BACnet C Worker на Steve Karg Stack с IPC v1, scope/generation fencing, ограниченными ReadProperty транзакциями, типизированным декодированием ACK и раздельной диагностикой Error/Abort/Reject/timeout. После native IPC tests — подключение Driver Manager/Point Runtime. До этого BACnet C Worker не считается интегрированным.
