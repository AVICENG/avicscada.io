# ADR — Единая архитектура протокольных драйверов AVIC (C Workers only)

**Статус:** принято; обязательное архитектурное решение  
**Дата:** 2026-12-01  
**Область:** все протокольные драйверы AVIC, Rust Supervisor, Rust Station Runtime, Python Engineering/Core  
**Приоритет:** это решение заменяет прежние исключения и варианты реализации драйверов.

## 1. Решение

1. Все протокольные драйверы AVIC реализуются как отдельные C Worker-процессы.
2. Единственное исключение KNX также отменено: KNX реализуется как C Worker и поддерживает только KNXnet/IP.
3. Python-драйверы, Python Adapter Host, Python subprocess launcher и Python-владение жизненным циклом драйверов не являются целевой архитектурой.
4. Rust Supervisor — единственный владелец запуска, остановки, watchdog, timeout, restart, process identity, fencing и recovery каждого Worker.
5. Rust Station Runtime — владелец Point/Signal Runtime, телеметрии, FBD, Command Engine и локального состояния команд.
6. Python Core/Engineering отвечает за конфигурацию, проект, компиляцию, каталог и deployment orchestration. Он не исполняет протокольный ввод/вывод и не владеет процессами драйверов.

Это решение не означает, что все драйверы уже переписаны на C или прошли acceptance. Реализация и миграция выполняются поэтапно.

## 2. Область KNX — только KNXnet/IP

В целевой scope KNX входят:
- KNXnet/IP Tunneling;
- KNXnet/IP Routing / Multicast;
- cEMI frame handling;
- Group Address read/write и обработка ответов;
- основные типы данных DPT с явной таблицей поддерживаемых типов;
- управление соединениями/туннелями, heartbeat, timeout, reconnect и bounded queues;
- корректная обработка sequence, duplicate, out-of-order, quality и timestamps;
- диагностические счётчики, ошибки и причины потери связи.

Не входят в scope AVIC KNX Worker:
- USB, UART, serial;
- TPUART и прямой доступ к последовательным KNX-интерфейсам;
- KNX TP через локальный последовательный адаптер;
- knxd как обязательная или опциональная runtime-зависимость AVIC;
- любые Python KNX adapters.

KNX IP Secure и KNX Data Secure не заявляются поддерживаемыми в первой реализации. Они могут быть добавлены только отдельным ADR/расширением scope, реализацией key management и security tests.

## 3. SNMP — отдельный C Worker

SNMP входит в обязательный набор C Workers и не реализуется как Python-плагин или Python Adapter Host.

Целевой профиль SNMP Worker:
- manager/poller: SNMP GET, GETNEXT и GETBULK для чтения OID;
- приём SNMP TRAP и INFORM на выделенном UDP endpoint с ограниченной очередью и защитой от flood;
- SNMPv3 authPriv (аутентификация и шифрование) — обязательный целевой защищённый профиль для production;
- SNMPv1/v2c допускаются только как явно включаемый legacy/interoperability режим, преимущественно read-only, с community из SecretStore; community не попадает в логи, конфигурационные экспорты и диагностические сообщения;
- SNMP SET выключен по умолчанию и может быть реализован только через Station Runtime Command Engine, с OWN/lease, fencing, deadline, idempotency policy и отдельным readback;
- UDP timeout/retry ограничены; повтор GET допустим по read policy, повтор SET после неопределённого исхода запрещён без явной idempotency/readback стратегии;
- OID bindings типизированы, ограничены по количеству/размеру и имеют явную конвертацию SNMP ASN.1 types → AVIC value/quality.

Первый C slice включает отдельный Worker process, общий IPC identity/fencing scope и ограниченный BER/SNMPv2c GET/Response codec с malformed-packet tests. Наличие codec не означает готовность сетевого polling, SNMPv3 security, traps/informs, SecretStore delivery или команд. Эти части остаются отдельными acceptance gates и не должны обозначаться как поддерживаемые до реализации и CI.

## 4. Единый контракт каждого C Worker

Каждый Worker обязан:
- запускаться и завершаться только через Rust Supervisor;
- иметь уникальные Worker ID, Driver Instance ID, Session ID, Artifact ID, Generation и Epoch;
- подтверждать READY только после проверки конфигурации и готовности протокольного стека;
- использовать аутентифицированный Worker Data/Control IPC с Station Runtime;
- публиковать телеметрию напрямую в Station Runtime; Supervisor не является hot data proxy;
- принимать физические команды только от Station Runtime Command Engine по обратному каналу;
- проверять generation/fencing, sequence, command_id, deadline и idempotency policy;
- разделять transport ACK, protocol ACK и физический readback;
- иметь bounded queues, rate limits, backpressure, storm isolation и resource limits;
- корректно обрабатывать timeout, disconnect, reconnect, restart, stale session и duplicate frames;
- публиковать канонические value/quality/timestamps/source_id/generation/sequence/status_flags/schema_version;
- не создавать параллельный Python путь к тому же физическому устройству.

## 5. Владение и потоки

**Control Plane:** Python Engineering → Rust Supervisor → lifecycle C Worker.  
**Telemetry Data Plane:** C Worker → Rust Station Runtime → Point/Signal Runtime → FBD / consumers.  
**Command Data Plane:** UI/API/FBD/Safety/Remote → Rust Command Gateway/OWN → bounded command IPC → C Worker → protocol result; физический readback возвращается отдельным telemetry feedback через Point/Signal Runtime.

Supervisor не маршрутизирует высокочастотные значения и команды. Python не запускает, не перезапускает и не завершает Workers.

## 6. Legacy и миграция

Любая существующая Python-реализация драйвера, Python Adapter Host или прежний launcher:
- помечается `LEGACY / NON-EXECUTING` в целевой конфигурации и документации;
- не может одновременно владеть тем же Driver Instance/физическим интерфейсом с C Worker;
- сохраняется только как миграционный материал до подтверждённой замены;
- удаляется отдельным изменением после проверки отсутствия production references, миграционных тестов и обновления документации.

Запрещено считать старый Python код частью целевой runtime-архитектуры или добавлять новые функции в него.

## 7. Architecture Gates — обязательные проверки для каждого драйвера

PR/изменение драйвера блокируется, если:
1. Worker не является C-процессом (KNX также);
2. lifecycle или recovery принадлежат Python либо другому компоненту вместо Rust Supervisor;
3. телеметрия/команды проксируются через Supervisor в hot path;
4. существует обход Command Engine или второй владелец физических команд;
5. ACK ошибочно трактуется как подтверждение физического состояния;
6. отсутствует generation/session/epoch fencing или проверка process identity;
7. нет bounded queues, backpressure, fairness и защиты от storm;
8. не определено поведение при рестарте, потере IPC, stale frame, duplicate command и неопределённом исходе записи;
9. нет contract, integration и fault-injection тестов для применимого поведения;
10. заявлена поддержка платформы/функции без фактического CI/acceptance.

Обязательная матрица тестирования каждого Worker:
- протокольные encode/decode и malformed frames;
- connect/disconnect/reconnect и сетевые таймауты;
- sequence/duplicate/out-of-order и stale generation;
- телеметрические storm/fairness/backpressure;
- команда, transport/protocol ACK, timeout и readback;
- аварийное завершение Worker во время чтения и во время записи;
- restart/recovery и fencing старой сессии;
- Windows и Linux, если обе платформы заявлены;
- ресурсные пределы и длительный soak test.

## 8. Порядок реализации

1. Закрыть Rust Supervisor и реальный Supervisor ↔ Station Runtime control/admission transport.
2. Завершить C Worker contract и общий harness/conformance suite.
3. Привести существующие Modbus C и BACnet C Workers к единому контракту.
4. Реализовать KNX только как C Worker для KNXnet/IP (Tunneling + Routing); USB/UART/TPUART/serial не входят в первую реализацию.
5. Реализовать SNMP только как C Worker: read-only SNMPv1/v2c foundation, затем SNMPv3 USM authPriv, GETNEXT/GETBULK и Trap/Inform по отдельным acceptance gates.
6. Перевести DriverManager на единый IPC contract; удалить старый Python process launcher после миграции и тестов.
7. Удалить/архивировать Python adapters как неисполняемый legacy после подтверждённой замены.

Порядок не разрешает начинать KNX или любой другой драйвер в обход незакрытых архитектурных gates.

## 9. Критерии завершения

Решение считается внедрённым только после:
- фактического C Worker для каждого заявленного протокола;
- Rust Supervisor lifecycle ownership и подтверждённого fencing/recovery;
- реального двунаправленного IPC с Station Runtime;
- прохождения contract/integration/fault-injection тестов;
- CI на каждой заявленной платформе;
- русскоязычной документации с точным перечнем реализованного и ограничений.

Архитектурное решение принято сейчас; промышленная готовность отдельных Workers должна подтверждаться отдельно по результатам кода и испытаний.


## 10. Уточнение по KNX и SNMP (2026-12-01)

- KNX: единственный scope первой реализации — KNXnet/IP over Ethernet, Tunneling + Routing. Python/xknx — LEGACY / NON-EXECUTING, не fallback. USB/UART/TPUART/serial и knxd не входят в первую реализацию. Secure profiles — отдельные будущие этапы после security acceptance.
- SNMP: обязательный отдельный C Worker. Python SNMP adapters не являются целевой архитектурой. Первая функциональная ступень — read-only SNMPv1/v2c; SNMPv3 USM authPriv, GETNEXT/GETBULK, Trap/Inform и SET имеют отдельные gates. SET остаётся запрещённым до Command Engine integration.
- На текущем этапе SNMP C BER/v2c codec и development IPC control harness являются фундаментом, но не production-ready протокольным Worker: UDP polling, Supervisor lifecycle registration, secure credential delivery, Station Runtime Data Plane и hardware/agent acceptance ещё не завершены.
