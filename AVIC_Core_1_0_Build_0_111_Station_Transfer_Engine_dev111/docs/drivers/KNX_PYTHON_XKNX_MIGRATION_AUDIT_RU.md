# KNX Python Driver — аудит и переход на XKNX (DEV324)

Дата: 29.11.2026  
Статус: audit + migration plan; XKNX runtime integration не завершена.

## 1. Зафиксированное архитектурное решение

KNX — согласованное исключение из C Worker архитектуры: протокольный движок остаётся Python и использует XKNX. KNX не запускается как C Worker и не становится скрытым fallback для BACnet/Modbus/SNMP. Его runtime должен иметь отдельную управляемую сессию/adapter, quality, диагностику и безопасное восстановление.

## 2. Фактическое состояние кода

В текущей ветке обнаружено:

- `pyproject.toml` содержит optional extra `knx = ["xknx>=4.1.1,<5"]`; `dev` также устанавливает xknx.
- `tests/test_knx_xknx_dependency_dev197.py` только проверяет, что `xknx.XKNX` и `xknx.io.ConnectionConfig` импортируются и major version равна 4.
- `DriverManagerService._build_knx_adapter()` объявляет `engine == "python"` и сообщение об обязательном Python/xknx, но фактически создаёт собственный `KnxTunnelingSession`.
- `KnxPointAdapter` принимает сырые cEMI frames, самостоятельно разбирает KNXnet/IP/cEMI и выполняет DPT decode через AVIC custom codec.
- `avic_core/network/knxnet_ip.py`, `knx_cemi.py`, `knx_tunneling.py` образуют собственную реализацию протокольного транспорта/парсинга.

**Вывод:** KNX сейчас Python по языку, но не XKNX по фактическому протокольному runtime. Установка зависимости и import test не доказывают использование XKNX. Это архитектурный разрыв, который нужно закрыть.

## 3. Целевой runtime

- Один XKNX instance на KNX driver instance; lifecycle сессии не разделяется между несвязанными станциями.
- Явный ConnectionConfig: gateway, local interface, port, connection type, индивидуальный адрес при необходимости.
- XKNX владеет KNXnet/IP tunneling/routing, reconnect, telegram processing и transport framing.
- Использовать `telegram_received_cb` и `connection_state_changed_cb` для получения telegrams и состояния соединения.
- Использовать штатный XKNX DPT/group-address mapping; не дублировать транспортный и DPT parser в AVIC.
- AVIC adapter отвечает за mapping group address → point, source driver identity, quality, timestamp, counters и публикацию в общий Point Runtime.
- По умолчанию — read-only monitor; GroupValueRead допустим только в явно заданном poll mode. GroupValueWrite/SET/actuation запрещены в первом acceptance профиле.
- Если DPT не поддержан/не определён, возвращать BAD_CONFIGURATION/UNCERTAIN согласно общей quality policy; не угадывать тип и не применять скрытый custom fallback.

## 4. Миграция без потери существующих функций

1. Зафиксировать API/поведение текущего KnxPointAdapter и его тесты.
2. Реализовать XKNX-backed session/adapter с изолированным asyncio lifecycle, ограниченной telegram queue и bounded shutdown.
3. Поддержать passive monitor, poll/read mode, timeout, gateway loss, reconnect, cancellation и clean stop.
4. Сохранить текущий формат binding: point_id, group_address, DPT и стиль адреса.
5. Сопоставить XKNX decoded telegram types/values и quality с AVIC Point Runtime.
6. Добавить интеграционные тесты с XKNX fake/transport test doubles и реальным KNX/IP gateway.
7. После полной parity убрать собственный runtime tunnel/parser из активного KNX пути. Не удалять исходники до проверки всех call sites и acceptance.
8. Обновить руководство инженера, конфигурационную схему и журнал сборки.

## 5. Acceptance

- Windows + Linux: XKNX dependency install, import, type compatibility, no import-time side effects.
- Connection: explicit gateway/local interface, connect/disconnect, connection state callbacks.
- Passive group telegrams: GroupValueWrite и GroupValueResponse, unknown/unmapped address, repeated telegrams.
- DPT mapping: supported types, invalid payload, unsupported DPT, 2-level/3-level/free address styles.
- Poll mode: one bounded read at a time, response correlation, timeout, unrelated telegrams do not satisfy request.
- Failure: gateway unavailable, disconnect during receive, reconnect, cancellation during stop, no leaked event-loop thread/task/socket.
- Isolation: one KNX instance failure does not affect other KNX instances, C Workers or Core.
- Security: no secrets in config/logs; KNX IP Secure/Data Secure only when explicit credentials and keyfile/SecretStore integration are implemented and tested.
- Hardware acceptance with at least one KNX/IP tunneling interface and a real KNX bus.
- Performance/soak: queue limits, telegram throughput, p95/p99 publication latency, 24h/72h run.

## 6. Не объявлять готовым

Пока XKNX реально не используется в runtime path, KNX не считается соответствующим архитектурному решению, даже если dependency test проходит. Текущая реализация остаётся временной и не удаляется до завершения миграции.
