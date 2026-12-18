# BACnet MS/TP — соответствие Niagara Link Layer

Дата: 2026-12-16  
Основа поведения: `niagara.zip`, `bacnet-rt.jar`, класс
`com.tridium.bacnet.stack.link.mstp.BBacnetMstpLinkLayer`.  
Цель: зафиксировать контракт перед подключением рабочего цикла AVIC. Это не заявление о готовности MS/TP.

## 1. Контракт Niagara

`BBacnetMstpLinkLayer` — конкретная реализация общего `BBacnetLinkLayer`,
а не отдельная BACnet-сеть. Общие Device Manager и Point Manager не
разделяются на BACnet/IP и MS/TP.

Параметры MS/TP link:
- `portName`, `mstpTrunk`;
- `baudRate`, `mstpAddress`;
- `maxMaster`, `maxInfoFrames`;
- `supportExtendedFrames`, `usageTimeout`.

Жизненный цикл:
1. `started()` приводит к `linkCommStart()`.
2. `linkCommStart()` получает платформенный MS/TP service и вызывает
   `startDriver(portName, trunk, baudRate, stationAddress, maxMaster,
   maxInfoFrames, listener)`; сохраняет handle и настраивает
   `usageTimeout`.
3. Изменение физических параметров порта/trunk требует остановки и
   повторного запуска связи.
4. Изменение скорости, локального MAC, max master и max info frames
   обновляет работающий сервис.
5. `stopped()` вызывает `linkCommStop()`, который останавливает driver
   по handle и очищает состояние запуска.
6. `sendRequest()` передаёт NPDU в link service с целевым MAC.
   Отправка NPDU на собственный MAC отклоняется.
7. Callback `receiveFrame()` передаёт принятый NPDU в общий BACnet
   Network Layer. Здесь не создаются отдельные Device/Point managers.

## 2. Эквивалент AVIC

| Niagara | AVIC |
|---|---|
| `BBacnetLinkLayer` | Общий BACnet Network Layer / transport boundary |
| `BBacnetMstpLinkLayer` | `avic_mstp_dlmstp_port` |
| `BBacnetMstpPlatformService.startDriver` | Rust Supervisor выдаёт serial lease и унаследованный FD/HANDLE; C adapter стартует upstream `dlmstp` |
| `sendRequest(NPDU)` | `avic_mstp_dlmstp_port_send()` → upstream `dlmstp_send_pdu()` |
| `receiveFrame(NPDU)` | `avic_mstp_dlmstp_port_poll()` → upstream `dlmstp_receive()` → NPDU к общему BACnet service |
| `stopDriver(handle)` | C adapter останавливает свой стек; физический handle освобождает только Rust Supervisor |

В AVIC upstream BACnet Stack является единственным владельцем MS/TP MAC,
token passing, frame codec, retry и receive/transmit state machine.
Не добавлять второй AVIC token/FSM/frame parser параллельно upstream.

## 3. Обязательные AVIC ограничения

- C Worker не открывает serial path и не закрывает унаследованный handle.
- Только Rust Supervisor выдаёт, отзывает и fencing-ует serial lease.
- Каждый вызов adapter проверяет generation; устаревшее поколение не
  может отправлять/принимать данные.
- При изменении физического порта/trunk требуется stop → revoke old lease
  → acquire new lease → start. Нельзя менять FD внутри активной сессии.
- Изменения baud/MAC/maxMaster/maxInfoFrames применяются к активному
  upstream MAC только после успешной проверки и конфигурации HAL.
- Ошибка I/O переводит сессию в faulted; не объявлять RUNNING после fault.
- NPDU из MS/TP должен попадать в общий BACnet service, который уже
  обслуживает BACnet/IP semantics (Who-Is/I-Am, ReadProperty, RPM,
  ReadRange и общие Device/Point managers). Нельзя заводить отдельные
  менеджеры или отдельный объектный каталог для MS/TP.

## 4. Состояние реализации на текущей ветке

Уже присутствует:
- конфигурационная модель MS/TP;
- проверка и конфигурация унаследованного serial handle;
- adapter над upstream generic `dlmstp` с callbacks для чтения/записи;
- generation fencing, запрет отправки на собственный MAC;
- ограничение RX-байтов за один poll, чтобы не блокировать IPC loop;
- C unit/PTY tests для конфигурации, HAL и ограниченного poll.

Ещё НЕ подключено и поэтому НЕ считается готовым:
- Supervisor lifecycle IPC в MS/TP `main.c`;
- активный bounded service loop, который одновременно обслуживает lifecycle,
  heartbeat и upstream MS/TP receive/transmit;
- передача полученного NPDU в общий BACnet service / APDU dispatcher;
- обратная маршрутизация NPDU-запросов общего BACnet service в MS/TP link;
- device-level simulator E2E: Who-Is/I-Am и ReadProperty через Rust
  Supervisor → C Worker → MS/TP → общий BACnet service;
- проверка stop/restart/reacquire и восстановления обмена после смены
  generation на реальном или детерминированном MS/TP peer.

Пока эти пункты не закрыты тестами, `main.c` обязан fail-closed и не
должен объявлять Worker состоянием RUNNING.

## 5. Критерии завершения

1. Один MAC: upstream `dlmstp`, без второго FSM.
2. Один BACnet service и один набор Device/Point managers для IP и MS/TP.
3. Реальный Supervisor start/configure/heartbeat/stop с generation fencing.
4. Двунаправленный NPDU bridge и bounded loop без потери кадров.
5. Simulator test: Who-Is/I-Am, ReadProperty, timeout/retry, malformed
   frame rejection, stop/restart и serial lease reacquisition.
6. Linux и Windows CI на одном exact HEAD; только после этого обсуждать
   готовность соответствующего среза.

