# DEV341-D — Python Core client для Host Control v1

## Архитектурная сверка

Проверено по действующим ADR в `main`:
- `docs/architecture/ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md`;
- `docs/architecture/ARCHITECTURE_CHANGE_GATE_RU.md`;
- DEV340-B Host Control API v1;
- DEV341-A local IPC design;
- DEV341-B framing;
- DEV341-C Linux UDS listener.

## Назначение и границы

Добавить явный Python-клиент для read-only Host Control API v1. Клиент — инструмент Control Plane для диагностики и inventory. Он не запускает Host, не владеет C Worker processes, не управляет точками и не участвует в Worker ↔ Station Runtime Data Plane.

Клиент не интегрируется в CoreApplication startup автоматически. Подключение выполняется явно вызывающим кодом; рестарт Python Core не должен перезапускать Runtime Host или Workers.

## Контракт

- Linux AF_UNIX stream endpoint.
- Одна операция на одно соединение.
- 4-byte big-endian length + UTF-8 JSON, 1..65536 bytes.
- Contract `avic.runtime.host`, version 1.
- Correlation через request_id; ответ с другим request_id отклоняется.
- Строгая проверка response envelope и запрет неизвестных полей.
- Timeout с единым абсолютным deadline на connect/send/receive.
- Ошибки транспорта, протокола и удалённого Host различаются.
- Никаких автоматических повторов: retry/reconnect policy принадлежит вызывающему слою и не может незаметно повторять будущие мутационные команды.

## Доступные операции

- `ping()`;
- `list_workers()`;
- `worker_status(worker_id)`.

Start/Stop/SendRequest не добавляются. Никаких произвольных executable paths, shell commands, credentials или секретов в API.

## Ограничения

- Реализован только Linux UDS backend; Windows Named Pipe client будет отдельным этапом.
- Нет CoreApplication lifecycle integration, daemon/service manager, installation provisioning или reconnect/reconciliation loop.
- Это клиентский transport foundation, не утверждение о полной готовности Runtime Host.
