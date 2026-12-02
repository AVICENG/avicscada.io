# DEV451–453 — BACnet/IP ReadProperty → Worker Data Plane publisher

Дата: 2026-12-02  
Статус: C PATH IMPLEMENTED / HOST DESCRIPTOR HANDOFF NOT IMPLEMENTED / NOT TESTED

## Сделано

- Добавлен `telemetry_publisher.h/.c` — отдельный C модуль BACnet Worker, использующий общий Worker Data Plane v1 frame codec и platform transport SDK.
- Конфигурация publisher принимается только внутри существующего authenticated Supervisor `configure` IPC envelope. Принимаются endpoint, ожидаемая PID и platform peer identity, bounded timeouts и point binding manifest.
- Manifest связывает точный BACnet tuple `object_type + object_instance + property_id + array_index` с AVIC `point_id`. Дубликаты BACnet tuple и повторное использование point_id отклоняются. При отсутствии array_index используется BACnet ARRAY_ALL.
- При успешном ReadProperty ACK и успешном typed application-value decode вызывается publisher. Только точное совпадение tuple публикуется; немаппированный read остаётся обычным engineering read и помечается `telemetry_delivery=unmapped`.
- Publisher формирует immutable Data Plane v1 frame с Worker ID и Generation из Supervisor IPC scope, sequence/correlation, typed value и source timestamp null (BACnet ReadProperty ACK не даёт source timestamp).
- Используется общий Linux UDS / Windows Named Pipe sender с peer PID + UID/GID или SID validation и bounded retry. Повторяется тот же frame. ACK трактуется только как ingress admission, в ответе IPC теперь явно используется `ingress_admitted`.
- Ошибка отправки/отказ ingress для mapped point возвращает `TELEMETRY_INGRESS_REJECTED`; значение не объявляется доставленным.
- Добавлены C unit tests на disabled mode, valid descriptor parsing, отсутствие точного binding, partial descriptor и duplicate tuple rejection.
- CMake подключает publisher к BACnet Worker и регистрирует publisher CTest.

## Архитектурные границы и незакрытые задачи

1. **Runtime descriptor handoff пока не подключён.** Rust Station Runtime уже владеет UDS endpoint manager и trusted ACTIVE Worker binding, но сейчас нет завершённого пути, который выдаёт endpoint descriptor BACnet Worker и безопасно добавляет его в configure envelope. Поэтому новый publisher не включится в реальной установке, пока Host не передаст эти поля.
2. **Point manifest authority пока не завершена.** C Worker проверяет форму и уникальность manifest, но Station Runtime ingress сейчас не сверяет каждый point_id с manifest, выпущенным из активного Station Artifact. Нельзя считать C-конфигурацию самостоятельным доказательством полномочий на публикацию произвольного point_id. Следующий этап — Rust-owned point allowlist, admission check до ACK и связь с Artifact ID/Generation.
3. C publisher пока публикует только после явного ReadProperty IPC вызова. Периодический poll scheduler, freshness timeout → COMM_LOST/STALE и автоматическая диагностика коммуникации ещё не подключены.
4. BACnet Status_Flags пока не читаются отдельным ReadProperty запросом; текущий encoder передаёт 0. Это не доказательство, что device Status_Flags очищены. Отдельное чтение/кэширование status flags требуется до полного качества production.
5. Discovery events не передаются через Data Plane. Write path остаётся disabled.

## Статусы

- SPECIFIED: общий Worker Data Plane v1; Linux UDS / Windows Named Pipe; trusted Worker ID/Generation; ACK = ingress admission.
- IMPLEMENTED: C publisher, exact BACnet tuple lookup, frame encode/send/retry, ReadProperty hook, CMake wiring и тестовые исходники.
- NOT IMPLEMENTED: Rust Host descriptor injection; Rust Runtime point allowlist / Artifact binding; poll scheduler; Status_Flags acquisition; discovery event path.
- TESTED: только проверка исходников и регистрации CMake/CTest по GitHub. Локальный CMake configure/build/CTest и Rust tests не запускались.
- ACCEPTED: нет. End-to-end BACnet/IP telemetry не принимается как готовая или production-ready.

## Следующий этап

Rust-owned handoff: Station Runtime должен выдавать ограниченный descriptor для конкретных ACTIVE Worker ID / Generation / process identity; Supervisor добавляет descriptor в configure без возможности подмены Python/Core; Runtime ingress проверяет point_id по allowlist активного Artifact до enqueue и до ACK. После этого — Linux и Windows exact-head build, CTest, Rust tests и fault/restart/lease tests.
