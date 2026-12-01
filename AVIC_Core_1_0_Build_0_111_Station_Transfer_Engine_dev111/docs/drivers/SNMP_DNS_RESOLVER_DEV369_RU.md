# SNMP C Worker — DEV369: bounded asynchronous DNS resolver

Статус: **DESIGN BASELINE / NOT IMPLEMENTED**. Этот документ фиксирует контракт следующего этапа. Он не означает, что DNS уже асинхронен или что SNMP polling готов.

## 1. Текущая проблема

Текущий `avic_snmp_udp_open()` вызывает системный `getaddrinfo()` синхронно. Тайм-ауты `SO_RCVTIMEO`/`SO_SNDTIMEO` действуют только после создания UDP-сокета и не ограничивают DNS. Следовательно, текущий вызов может блокироваться дольше заданного transport timeout. Это блокер для production polling task.

Запрещено считать перенос обычного `getaddrinfo()` в неограниченное число detached threads решением: зависшие resolver-вызовы создадут неограниченное накопление потоков, а преждевременное освобождение request/context приведёт к use-after-free.

## 2. Выбранная техническая линия

Рассматривать **c-ares** как единый кроссплатформенный асинхронный DNS backend для Windows и Linux. До добавления зависимости требуется подтвердить:
- доступность и поддерживаемую версию пакета на обеих CI-платформах;
- точные CMake imported target / pkg-config имя;
- лицензию, ABI и статическую/динамическую поставку;
- корректную обработку IPv4/IPv6 и системной DNS-конфигурации;
- cancel/drain semantics и корректное освобождение callback context;
- работу с monotonic deadline и ограниченным числом sockets/queries.

Не вводить разные resolver реализации для Windows/Linux без отдельного ADR. Не использовать собственные DNS UDP/TCP пакеты и не реализовывать частичный DNS parser.

## 3. Владение и ограничение ресурсов

- Resolver принадлежит одному выделенному SNMP transport task; не принадлежит protocol timing loop и не вызывается из Worker IPC reader.
- Максимум одна активная DNS resolution на Worker transport task. Ожидающие запросы остаются в уже ограниченной poll queue; новые запросы не создают новые resolver threads/channels без лимита.
- У каждого запроса фиксируются request ID, host, port, absolute monotonic deadline, Generation и Epoch.
- Лимиты: host ≤253 ASCII bytes (пока IDNA отдельно не утверждён), bounded address result count, bounded resolver sockets, bounded query lifetime. Никаких неограниченных heap списков и бесконечных повторов.
- Numeric IPv4/IPv6 literal должен проходить без DNS query.
- DNS callback не выполняет UDP connect/exchange, retry sleep, WAL/IPC или пользовательские callbacks. Он только сохраняет bounded result/status в принадлежащий resolver task контекст.

## 4. Асинхронный lifecycle

Состояния запроса:
`IDLE → PENDING → COMPLETED | FAILED | TIMED_OUT | CANCELLED | STALE`.

- Запуск запроса принимает неизменяемый snapshot Generation/Epoch и absolute monotonic deadline.
- Event loop обслуживает c-ares sockets и ближайший timeout неблокирующим способом; верхняя граница ожидания ограничивается ближайшим poll/stop/deadline событием.
- При deadline запрос отменяется, но context нельзя освобождать, пока backend гарантированно не завершил callback/drain lifecycle.
- После STOP/revoke новые запросы не принимаются; активный query cancel/drain; никакой результат не может оживить закрытый Worker.
- После смены Generation/Epoch результат старого запроса маркируется STALE и не может открыть socket или попасть в Runtime.
- Если backend не может подтвердить безопасное завершение в заданном bounded stop budget, Worker не объявляет graceful stop успешным. Возвращает failure supervisor; дальнейшее containment/kill — ответственность Rust Supervisor. Нельзя detached thread оставить работающим после освобождения контекста.
- Один абсолютный deadline проходит через DNS, socket creation/connect и первую UDP exchange. Нельзя начинать новый полный timeout на каждом этапе и тем самым умножать общее время.

## 5. Результат DNS и выбор адреса

- Разрешены только AF_INET/AF_INET6 UDP адреса; результат ограничивается фиксированным максимумом.
- Порядок адресов сохраняется согласно resolver policy. Попытки адресов ограничены общим deadline и общим лимитом, не создают неограниченную серию socket attempts.
- Каждый address candidate проверяется на валидность family/length/port перед socket/connect.
- DNS TTL не превращается в бессрочный кэш. Любое кэширование — отдельный bounded механизм с TTL, generation scoping и тестами.
- DNS error taxonomy отделена от socket native error taxonomy. NXDOMAIN/invalid name — terminal; временные resolver/network failures могут быть retryable только после явной таблицы кодов c-ares и отдельного теста на обеих платформах. Unknown остаётся non-retryable.
- DNS retry использует тот же bounded retry planner и абсолютный deadline, но не смешивает DNS native codes с Winsock/errno classifier.

## 6. Обязательные проверки до включения

1. Numeric IPv4/IPv6: DNS backend не вызывается.
2. Быстрый DNS success: IPv4 и IPv6; несколько адресов; malformed/empty result.
3. NXDOMAIN, SERVFAIL, refused, timeout, malformed response, resolver unavailable.
4. Resolver never responds: deadline соблюдён, query отменён, callback context не освобождается преждевременно.
5. STOP/revoke во время pending query; callback после отмены; повторный STOP.
6. Generation/Epoch меняются во время lookup: поздний ответ не создаёт socket и не проходит admission.
7. Заполненная poll queue, одновременные запросы, повторный host, resource cap.
8. DNS response после deadline и после cancellation.
9. Supervisor hard containment при backend shutdown timeout; никаких заявлений о graceful stop.
10. Windows 2025 + Linux CI, ASan/UBSan Linux, leak checks, повторные циклы init/cancel/destroy.
11. Fault injection для callback ordering, cancellation race, socket exhaustion, resolver fd/socket closure.
12. Проверка, что Worker control reader и protocol timing loop не блокируются DNS.

## 7. Архитектурные запреты

- Python DNS fallback запрещён.
- C Worker не запускает вспомогательные процессы и не управляет своим process lifecycle.
- Rust Supervisor остаётся единственным владельцем process containment и hard kill.
- DNS не проходит через Supervisor как hot data path.
- DNS результат сам по себе не подтверждает доступность SNMP agent и не считается успешным poll.
- Никаких SNMP retry до классификации конкретной DNS ошибки; unknown — fail closed.
- Никакой DNS результат не является durable event identity.

## 8. Текущий статус и следующий шаг

Сейчас DNS по-прежнему синхронный в `avic_snmp_udp_open()`. Production polling task не реализован. Следующая реализация должна начаться с dependency/license/CI audit c-ares, затем отдельного resolver module и его state-machine tests; только после этого transport open будет переведён на async API. До завершения этого этапа SNMP C Worker остаётся foundation, не operational-ready.
