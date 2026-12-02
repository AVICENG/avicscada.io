# SNMP C Worker — DEV352 foundation

**Статус:** SPECIFIED / PARTIALLY IMPLEMENTED (DEV361 UDP transport foundation). Это не production-ready SNMP Worker.

## Нормативное размещение

SNMP реализуется отдельным C Worker под Rust Supervisor. Python adapter не является целевым runtime и не может использоваться как fallback. Worker обязан использовать общий `avic.driver.ipc` и тот же набор fencing identity: Artifact ID, Generation, Session ID, Epoch и Control Revision. Telemetry идёт непосредственно в Station Runtime Data Plane; команды проходят через Command Engine.

## Что реализовано в DEV352

- C11 BER definite-length TLV reader с проверками границ и отказом от indefinite/non-minimal length encodings.
- SNMPv2c GET request builder and response decoder: version/community, PDU, request-id correlation, error-status/index, OID equality and bounded VarBind value.
- OID encode/decode with arc-count and integer-overflow bounds.
- Worker executable `avic-snmp-c-worker` with framed `avic.driver.ipc` READY v1/heartbeat/configure/stop control harness; scope binds Installation/Project/Station/Artifact/Session/Driver/Worker/Generation/Epoch/Control Revision.
- CMake/CTest codec suite и CI pipeline для Linux, Windows и ASan/UBSan.
- DEV361/362: отдельный cross-platform UDP transport module (IPv4/IPv6 resolver, connected UDP peer filtering, bounded send/receive timeout, CLOEXEC/non-inheritable socket, datagram ceiling, explicit oversized/truncated response rejection); transport API + loopback integration tests (successful BER GET/response, connected-peer filtering against a forged loopback datagram, timeout, oversized datagram) and Windows `ws2_32` linkage.

## Что НЕ реализовано

- DEV361 UDP socket primitive exists, but it is not wired into `poll`, a deterministic local loopback UDP integration test now exercises a BER GET request, correlated v2c response decode, timeout, and oversized/truncated datagram rejection; no external hardware/agent acceptance test exists, and there is no Station Runtime Data Plane client. DNS resolution can block and socket exchange is blocking up to configured timeout; both must run only in a dedicated bounded transport task, never the protocol/control loop. Framed stdin/stdout is a development control harness only; it is not authenticated production IPC and is not registered with Rust Supervisor.
- Нет UDP GET polling, GETNEXT/GETBULK, retry/rate policy, walk engine или point bindings. The codec request-id/response correlation is a unit-tested primitive only.
- Нет SNMPv3 USM authPriv; community credentials не подключены к SecretStore.
- Нет Trap/Inform receiver, deduplication или durable event acknowledgement.
- SET отключён и не реализован.
- Нет аппаратного/реального agent acceptance, soak, fuzz corpus или production readiness.

## Следующие обязательные срезы

1. Завершить BER parser negative/fuzz tests и VarBind decoder.
2. Wire UDP transport into a dedicated bounded SNMP transport task; add peer-filtering and reconnect tests; implement bounded retry/rate scheduler and read-only SNMPv1/v2c GET/GETNEXT/GETBULK. Current loopback test is a transport/codec fixture, not a full SNMP agent or production task.
3. Подключить общий IPC identity/fencing, Supervisor READY и direct Station Runtime Data Plane ingress.
4. Реализовать SNMPv3 USM authPriv с secure secret delivery и replay protection.
5. Добавить traps/informs с bounded queues и durable event semantics.
6. SET только после Command Engine integration, RBAC/lease/interlock и readback semantics.

**Готовность:** C BER/v2c codec and development control harness IMPLEMENTED.

- Exact HEAD `437f18a62748fcda9ce9f94ed85e8f2a6929457e`: Linux CMake build + CTest + READY/configure/heartbeat/graceful-shutdown/full stale-scope smoke PASSED; Linux ASan/UBSan build + CTest PASSED; Windows CMake configure/build + CTest + same fenced Worker smoke PASSED.
- The tested smoke checks stale Installation/Project/Station/Driver/Worker/Artifact/Generation/Session/Epoch/Control Revision and graceful shutdown.
- Later branch changes are Architecture Gate rule corrections only; exact latest branch HEAD still requires the final gate/CI rerun before merge.
- UDP polling, SNMPv3, Trap/Inform, production Supervisor/Station Runtime integration and production acceptance remain NOT IMPLEMENTED.


## DEV361 — UDP transport foundation (not protocol-ready)

The transport API is deliberately separate from BER codec and Worker control IPC:
- `avic_snmp_udp_open()` resolves a configured host and connects a UDP socket to the selected peer. Connected UDP applies kernel peer filtering; the caller cannot receive datagrams from a different source endpoint on that socket.
- IPv4 and IPv6 are selected through `getaddrinfo(AF_UNSPEC)`.
- Send and receive socket timeouts are bounded to 10–60000 ms. This API is blocking and MUST only be called from a dedicated bounded transport task, never the Worker control loop or a protocol timing loop.
- POSIX sockets are marked `FD_CLOEXEC`; Windows sockets are marked non-inheritable and use Winsock lifecycle management.
- Request and response datagrams are capped at 65507 bytes. Truncated/oversized datagrams are rejected explicitly; a truncated BER response must never be decoded as a valid response.
- DNS resolution is not bounded by the socket timeout. Production configuration must resolve/validate endpoints off the protocol loop and define DNS refresh/reconnect behavior.
- The API has no retry policy, no rate scheduler, no request multiplexing and no SecretStore integration. One outstanding exchange per transport handle is the current safe usage contract.
- `poll` remains NOT_READY until UDP task lifecycle, SecretStore credential delivery, request-ID allocation/correlation, BER validation, rate limiting, timeout/retry policy and Station Runtime Data Plane integration are implemented and tested.

DEV361 does not add protocol writes, disk persistence, a Python fallback, or any event durability claim.


## DEV362 — loopback transport/codec integration

The CTest loopback fixture binds an ephemeral IPv4 loopback UDP port and exercises the actual C client transport with a BER-encoded SNMPv2c GET. It returns a correlated Response-PDU fixture and verifies community, request-id, OID and decoded value through `avic_snmp_decode_response_v2c()`. The same socket then verifies bounded receive timeout and rejection of an oversized datagram. The fixture uses a platform thread and `Threads::Threads` so it runs on Windows and Linux without external network dependencies.

This is not yet an external SNMP agent acceptance test, now verifies kernel connected-UDP peer filtering against a second local source socket, and does not implement retry/rate policy or a long-lived transport task. `poll` remains NOT_READY.


DEV362 peer-filtering acceptance: `avic_snmp_udp_local_port()` exposes the ephemeral local UDP port for diagnostics/tests only. The loopback fixture sends a forged datagram from a second source socket to that port while the transport is connected to the legitimate agent endpoint. The exchange must ignore the forged packet and return the legitimate configured receive timeout. This proves the connected socket's peer filter for the tested OS; production firewall/network threat acceptance remains separate.


## DEV363 — UDP handle lifecycle hardening

The transport now has an explicit `avic_snmp_udp_init()` precondition. The lifecycle cookie distinguishes initialized handles from accidental zeroed/uninitialized storage; `open()` rejects uninitialized handles and duplicate opens, preventing silent socket replacement/leak. `exchange()`, local-port diagnostics and `close()` validate lifecycle state. `close()` remains idempotent for an initialized handle. Callers must initialize each handle exactly once before first use and must serialize open/exchange/close; this API is not concurrently thread-safe. No scheduler or protocol polling has been activated in `main.c`.

Windows handle inheritance: DEV363 replaces the prior socket creation path with `WSASocket(..., WSA_FLAG_NO_HANDLE_INHERIT)`. A socket is therefore created non-inheritable at creation time; `SetHandleInformation` is not used on a Winsock `SOCKET` (it is not a kernel `HANDLE`). Linux continues to set `FD_CLOEXEC` before connecting. This is a resource inheritance boundary only; it does not substitute for Supervisor process identity, ACL, or job-object containment gates.


## DEV364 — bounded SNMP request-id allocator

Added `avic_snmp_request_id_pool`, a fixed-capacity (256 active IDs) allocator owned by the future single SNMP transport task. It allocates positive signed 31-bit request IDs, avoids collisions with all currently active requests, wraps `INT32_MAX` to 1, and releases IDs only after the request lifecycle is terminal. Exhaustion is explicit (`AVIC_SNMP_REQUEST_ID_CAPACITY_EXHAUSTED`); IDs are never silently reused while active. The API is intentionally single-owner/no-lock and must not be called concurrently. It is transport correlation only: SNMP request-id is not a durable event identity and MUST NOT be used as the Critical Event Journal idempotency key. CTest and Architecture Gate now include this module. The allocator is not yet wired into polling because the bounded task and SecretStore credential handoff are not yet approved/implemented.


## DEV365 — bounded retry planner

Added a pure retry planner with `max_attempts` (1–10), base delay, capped exponential delay, bounded caller-supplied jitter and an absolute monotonic deadline. It does not sleep, create timers, generate randomness, or retry errors by itself: the future single-owner transport task must classify a failure as retryable, obtain jitter from the approved RNG, schedule the returned delay and enforce the same overall request deadline. If the computed delay would reach or cross the deadline, the planner refuses the retry. The planner is deliberately not connected to the current synchronous UDP primitive or Worker control loop. A generic UDP `IO_ERROR` must not automatically be considered retryable until platform error classification is made explicit.


## DEV366 — bounded poll admission queue (не transport task)

Добавлен отдельный C11 модуль `avic_snmp_poll_queue`:
- фиксированная очередь на 64 запроса; никаких динамических аллокаций, диска, WAL или spool;
- FIFO, явные FULL / EMPTY / duplicate operation ID и строгая проверка host/profile, порта, timeout и OID;
- запрос хранит только `credential_profile` reference. Community/auth/privacy secret bytes, ключи и connection strings в структуре отсутствуют;
- каждый элемент привязан к Generation + Epoch. Устаревшая пара отвергается;
- STOP/revoke закрывает admission и очищает только ещё не начатые элементы; повторное открытие требует строго возрастающих Generation и Epoch;
- API single-owner; физический transport task, in-flight cancellation и STOP/ACK ещё не подключены.

Текущий Python SecretStore не предоставляет native credential broker. Поэтому DEV366 не реализует получение community/v3 secrets, не помещает секреты в обычный IPC/configuration и не подключает очередь к `main.c` или UDP polling. До запуска polling требуется отдельный аутентифицированный, scoped, short-lived credential broker/session contract, согласованный с Rust Supervisor; Worker не получает доступ к SecretStore-файлам или Core DB.

**Проверки:** добавлен CTest `snmp-bounded-poll-queue` для FIFO-порядка, duplicate pending IDs, capacity, cancellation, reactivation, stale generation/epoch, timeout, host и OID validation. CI/Architecture Gate должны подтвердить компиляцию на Windows/Linux; до этого статус IMPLEMENTED / CI-PENDING, не TESTED / ACCEPTED.


## DEV367 — native socket error classification

UDP transport теперь сохраняет исходный native error последнего exchange и предоставляет явный классификатор:
- `RETRYABLE`: только ограниченный перечень временных ошибок платформы (EINTR, EAGAIN/EWOULDBLOCK, ETIMEDOUT, ENOBUFS; Windows WSAEINTR, WSAEWOULDBLOCK, WSAETIMEDOUT, WSAENOBUFS);
- `TERMINAL`: только известные локальные постоянные ошибки аргументов/доступа/семейства или локального адреса/размера; ошибки ECONNREFUSED/WSAECONNRESET и маршрутизации (EHOSTUNREACH/ENETUNREACH) остаются UNKNOWN — их временность зависит от сети/endpoint;
- `UNKNOWN`: неизвестный ненулевой код; по умолчанию повтор запрещён;
- `NONE`: native error отсутствует; повтор также не разрешается только на основании этого результата.

POSIX EINTR больше не маскируется под timeout: exchange возвращает IO_ERROR, сохраняет EINTR, а отдельный classifier сообщает, что ошибка допускает повтор. Тайм-аут остаётся отдельным UDP_TIMEOUT и сохраняет EAGAIN/EWOULDBLOCK либо ETIMEDOUT. Ошибки send/recv фиксируются до любых следующих socket-вызовов. Усечённая датаграмма получает EMSGSIZE/WSAEMSGSIZE и terminal-класс.

Добавлен `snmp-native-error-policy` CTest для платформенных временных/постоянных/неизвестных кодов; loopback UDP test дополнен проверкой, что реальный receive timeout сохраняет native error и классифицируется как retryable. Architecture Gate требует source/header/test/CMake markers.

**Ограничение:** DEV367 пока предоставляет классификатор, но ещё не подключает его к polling task (task не реализован). Retry planner по-прежнему получает retryable boolean от вызывающего слоя. Никаких повторов внутри UDP transport нет.
**Статус:** IMPLEMENTED / CI-PENDING. До Windows/Linux CI и sanitizer PASS не считать платформенную реализацию подтверждённой.


## DEV368 — обязательный шлюз классификации перед retry planner

Добавлен отдельный C-модуль `avic_snmp_retry_gate`. Его API принимает исходный `int32_t native_error` и сам вызывает `avic_snmp_udp_classify_error()`, а не доверяет переданному вызывающим слоем boolean или enum. Только после классификации он вызывает чистый retry planner:
- `RETRYABLE` — допускает планирование повтора, но только если не исчерпан лимит попыток и delay вместе с jitter строго помещается до абсолютного monotonic deadline;
- `NONE`, `TERMINAL`, `UNKNOWN` — всегда возвращают `AVIC_SNMP_RETRY_NO` и нулевую задержку;
- неизвестный native error и некорректные аргументы — `AVIC_SNMP_RETRY_INVALID_ARGUMENT`, задержка предварительно обнуляется;
- шлюз не выполняет sleep, таймеры, RNG, UDP I/O или сам retry. Он не переносит retry в Worker control/protocol loop.

Добавлен отдельный CTest `snmp-error-retry-gate`: проверяются платформенные retryable/terminal/unknown native codes (WSA* на Windows, errno на POSIX), нулевой код NONE, неизвестный INT32_MAX, запрет повтора для NONE/TERMINAL/UNKNOWN, разрешение только RETRYABLE, NULL policy, exhausted attempts и deadline. Architecture Gate требует исходники, тест и регистрацию отдельной CMake/CTest цели.

**Ограничение:** шлюз ещё не подключён к polling task — production task по-прежнему отсутствует. В будущем transport task обязан передавать сохранённый native error в этот API, а не вызывать `avic_snmp_retry_plan()` напрямую и не выбирать retry class самостоятельно. Сам planner остаётся низкоуровневой математической функцией; Architecture Gate запрещает считать отдельный planner доказательством корректного error/retry policy.

**Статус:** IMPLEMENTED / CI-PENDING. До прохождения Linux, Windows, sanitizer и Architecture Gate на одном точном HEAD результат не считается проверенным.


## DEV369A — c-ares dependency pin and cross-platform CMake integration

Перед реализацией resolver закреплена upstream-зависимость c-ares:
- release: `1.34.9` (security release от 19 октября 2026);
- source artifact: официальный GitHub release archive `c-ares-1.34.9.tar.gz`;
- SHA-256: `9364b70a12eb59a06830fb488d9357f90100dff0d98b23ea3593a183d43e6f2f`;
- lock-файл: `deps/c-ares.lock.cmake`; CMake FetchContent проверяет `URL_HASH SHA256` до сборки;
- сборка только static (`CARES_STATIC=ON`, `CARES_SHARED=OFF`), без upstream tools/tests/install; thread-safety включён;
- SNMP UDP transport транзитивно линкуется с `c-ares::cares`, Windows/Linux используют один и тот же pinned source и target contract.

CMake linkage пока является dependency integration, а не заменой синхронного `getaddrinfo()`: production resolver API, event-loop ownership, cancellation lifetime и Generation/Epoch fencing ещё не реализованы. FetchContent требует доступ к GitHub release URL на configure time; CI должен проверить реальное извлечение архива, SHA-256, сборку и link на Ubuntu и Windows. До exact-head CI PASS статус только IMPLEMENTED / CI-PENDING.


## DEV369B — resolver lifecycle guard (не DNS transport)

Добавлен отдельный одно-владельческий C-модуль `snmp_resolver_guard.c/.h`:
- один активный запрос на guard; request ID, Generation, Epoch и абсолютный monotonic deadline фиксируются в token;
- `cancel()` и смена Generation/Epoch закрывают приём результата, но не освобождают callback context и не разрешают повторное использование слота до callback drain;
- поздний callback после cancel/fence получает CANCELLED; callback по истёкшему deadline получает LATE; повторный callback отвергается;
- зависший запрос остаётся BUSY; принудительное очищение допускается только после уничтожения c-ares channel и доказанного quiescence callback-ов через отдельный shutdown API;
- API single-owner-thread: никаких внутренних mutex, скрытых потоков или DNS вызовов.

CTest `snmp-resolver-lifecycle-guard` моделирует cancel без callback (hang), callback после cancel, поздний callback после Generation/Epoch fence, deadline, duplicate callback и повторный admission. Это fault-injection уровня lifecycle contract, не интеграционный тест c-ares.

**Ограничение:** guard пока не вызывает `ares_getaddrinfo()`, не владеет c-ares channel/event loop и не заменяет синхронный `getaddrinfo()` в `snmp_udp.c`. Реальный DNS resolver, c-ares cancellation callback ordering, socket/event loop и shutdown/reap должны быть следующим отдельным шагом. Не считать DEV369B production resolver.


## DEV369C — fail-closed callback ownership correction

Code review DEV369B выявил опасную возможность: публичный shutdown_quiesced() позволял вызывающему коду очистить guard в состоянии pending/cancelled, хотя сам модуль не мог доказать уничтожение c-ares channel или отсутствие callback-а. Этот API удалён. Если callback завис или не пришёл, слот остаётся занятым; локальное освобождение запрещено. Окончательная reclamation выполняется только внешним lifecycle процесса после реального channel teardown и подтверждённого join/quiescence, не через reset guard.

Дополнительно callback с token, не совпадающим с активным запросом, теперь возвращает CALLBACK_TOKEN_MISMATCH, никогда не принимает результат, но фиксирует факт callback drain, чтобы слот не завис навсегда после реально доставленного, но некорректного callback-а. Добавлен соответствующий тест.

Это усиливает lifecycle guard, но не является c-ares adapter и не доказывает callback ordering реальной библиотеки.


## DEV369D — первый c-ares adapter (owner-thread event pump)

Добавлен отдельный avic-snmp-cares-resolver, связанный с закреплённым c-ares::cares. Канал и callbacks обслуживаются только одним выделенным resolver owner thread. Реализованы init/channel lifecycle, bounded socket registry (16), socket readiness через select(), dispatch через ares_process_fds(), timeout через ares_timeout(), один активный lookup, guard token с Generation/Epoch/deadline, cancel через ares_cancel(), callback drain и явный retire. Адрес копируется из c-ares результата до ares_freeaddrinfo(); callback-контекст остаётся частью resolver до drain.

Добавлен loopback/numeric-address adapter test без внешнего DNS. CMake/CTest, warnings-as-errors, sanitizer target и install обновлены.

Ограничения: adapter пока не подключён к snmp_udp_open() или SNMP polling worker; текущий getaddrinfo() не заменён. Отдельно требуются проверка cancellation callback ordering на реальных DNS timeout/late response, multi-socket stress, Windows/Linux CI и process shutdown/reap fault injection. API вызывается только на одном owner thread; select() ограничен 16 сокетами и 1-секундным шагом. Один процесс — один владелец c-ares library init/cleanup.


DEV369E расширяет adapter fencing: смена Generation/Epoch вызывает guard fence и c-ares cancellation на том же owner thread; новый запрос не допускается до callback drain и retire. Добавлены тесты немедленной отмены и fencing старого поколения. Эти проверки моделируют API callback lifecycle; сетевые задержки и фактический Windows/Linux runtime остаются задачей CI и последующих fault-injection испытаний.


DEV369F hardening note: resolver socket registry now fails closed if a POSIX descriptor cannot safely be represented in select()'s FD_SET range; no out-of-range FD_SET operation is attempted. c-ares timeout calculation uses separate maximum/output timeval objects to avoid aliasing. Windows select() retains Winsock's descriptor-set semantics.


DEV369H callback reentrancy hardening: resolver API calls made from inside the c-ares result callback are rejected until callback dispatch returns; callback context cannot be retired or destroyed reentrantly. The process-global c-ares library lifecycle is guarded so a second resolver instance cannot independently call library init/cleanup while the first owns it. The API remains single-owner-thread by contract. Sanitizer CMake targets are now split so BUILD_TESTING=OFF does not reference test executables that were not created.


DEV369H test/gate completion: c-ares is process-global, therefore the Worker enforces exactly one resolver instance per process. Added regression test that a concurrent second instance is rejected and a new instance can be initialized after the first has been fully destroyed. Architecture Gate now checks callback reentrancy guard, process-global lifecycle guard, and corresponding regression assertions.


DEV369J absolute-deadline enforcement: resolver owner-thread step now checks the request's monotonic absolute deadline before waiting for socket readiness. On expiry it transitions the lifecycle guard to cancellation, calls ares_cancel() on the owner thread, drains the callback, and reports ARES_ETIMEOUT (distinct from operator cancellation/fencing, which report ARES_ECANCELLED). Added a deterministic already-expired-deadline test. This deadline is enforced by the resolver event pump; caller must continue pumping it and must not block the owner thread elsewhere.


DEV369J refinement: a resolver callback that arrives after its absolute deadline is now reported as ARES_ETIMEOUT even if c-ares completed it synchronously before the event pump had an opportunity to run its deadline cancellation path. Added a numeric-address regression case to cover immediate/early callback timing.


DEV370A resolved-address UDP socket path: added avic_snmp_udp_open_resolved(), which accepts only AF_INET/AF_INET6 sockaddr values, validates address length, applies port and bounded timeouts, marks POSIX descriptors close-on-exec, and connects without getaddrinfo(). Added loopback SNMP GET regression using the resolved-address API. Existing hostname open() still uses synchronous getaddrinfo(); c-ares is not yet wired into polling. Architecture Gate checks the DNS-free API and test.


DEV370D resolver-to-UDP endpoint integration test: added a cross-platform CTest that resolves a numeric IPv4 endpoint through the pinned c-ares adapter, drains the callback, then passes the copied sockaddr to avic_snmp_udp_open_resolved() and verifies the connected UDP socket/local port. The test deliberately does not perform SNMP polling, credential access, or protocol retries. It proves the DNS-free handoff between resolver and transport only. Poll scheduler and Worker IPC remain unimplemented.
