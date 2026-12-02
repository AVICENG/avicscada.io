# AVIC Core — DEV402: terminal STOP admission fence для Modbus TCP/RTU C Workers

Дата: 2026-12-02
PR: #124 (Draft)
Ветка: `feature/c-native-workers-next-wave-dev353b`

## Найденный дефект

При валидном STOP v1 Modbus Worker закрывал libmodbus transport и отправлял точный `stop_ack`, но не устанавливал terminal stopping fence. В отличие от BACnet/IP Worker, после ACK Modbus process loop мог попытаться обработать уже поставленный в Host Control pipe следующий IPC frame до того, как Supervisor закроет stdin.

Это не должно зависеть только от корректного поведения отправителя: STOP обязан прекращать admission команд на стороне самого Worker.

## Исправление

В общем C entrypoint, используемом двумя разными executable:

- добавлен state `stopping`;
- после строгой проверки STOP v1 Worker закрывает Modbus transport, устанавливает `stopping = 1` и только затем формирует `stop_ack`;
- после установки terminal fence любой последующий IPC frame отклоняется до dispatch команд и не может выполнить read/configure/start/write/get_status;
- TCP и RTU остаются двумя отдельными executable с compile-time transport profiles; общий entrypoint не объединяет их lifecycle.

Невалидный STOP не устанавливает fence и не получает ложный ACK. Запись по-прежнему запрещена.

## Регрессия

Compiled-worker IPC acceptance теперь после корректного STOP ACK отправляет дополнительный `get_status` frame до закрытия stdin. Ожидается:

- Worker не отвечает на post-STOP command;
- Worker завершает IPC loop с protocol failure;
- тест проверяет отсутствие дополнительного frame и exit code 3.

Architecture Gate дополнен проверками terminal fence в C source и post-STOP regression в тесте.

## Архитектурная сверка

- STOP v1 остаётся частью Host Control lifecycle, не Data Plane.
- Supervisor проверяет точный scope, Generation, correlation ID, lifecycle attempt и OS process identity.
- STOP ACK не равен факту завершения процесса; Supervisor обязан drain до EOF и выполнить bounded OS reap.
- C Worker не владеет собственным process lifecycle и не запускает/перезапускает другие процессы.
- Worker не получает право обходить Command Gateway; write path остаётся disabled.
- Никакой telemetry proxy через Supervisor не добавляется.

## Проверки и ограничения

| Проверка | Статус |
|---|---|
| Modbus TCP/RTU terminal STOP fence | IMPLEMENTED |
| Compiled-worker post-STOP regression | IMPLEMENTED; exact-head CI pending |
| Architecture Gate marker enforcement | IMPLEMENTED; exact-head CI pending |
| Linux/ASan/UBSan/LeakSanitizer | Ожидается exact-head AVIC Core CI |
| Windows UCRT64 | Ожидается exact-head AVIC Core CI |
| Rust Supervisor STOP drain/reap fault matrix | Отдельный обязательный gate |
| Worker Data Plane integration для Modbus | Не закрыта этим изменением |
| Rust Supervisor как единственный production process owner в Core runtime | Не закрыто этим изменением |
| Physical COM/tty, RS-485, unplug/replug, bus contention, soak | Не проверено |

DEV402 закрывает только terminal admission fence в Modbus STOP v1. Он не означает production acceptance Modbus TCP/RTU и не закрывает оставшиеся архитектурные или аппаратные ворота. PR #124 остаётся Draft.
