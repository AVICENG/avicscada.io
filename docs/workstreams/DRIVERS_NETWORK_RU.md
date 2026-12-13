# Рабочее направление: драйверы и сеть

## Цель
Реализовать промышленную protocol I/O подсистему AVIC: C workers для протоколов под полным контролем Rust Supervisor, с отображением устройств и точек в общей инженерной модели и HTML tree.

## Приоритет
1. BACnet/IP и Modbus TCP — параллельные основные направления.
2. BACnet MS/TP — отдельный C worker с реальным serial-port lease.
3. Modbus RTU — отдельный C worker с реальным COM/TTY ownership.
4. Затем дополнительные протоколы по утверждённому backlog.

## Область работ
- Network/driver/device/point discovery и canonical mapping.
- Read/poll/subscribe, datatype conversion, scaling, status/quality, timeout/retry.
- Write/command request через Rust-owned command path; подтверждение отдельно от намерения.
- C worker protocol implementation и IPC contracts.
- Rust Supervisor lifecycle: prepare → ready → activate → renew → revoke; fencing generation/epoch; restart/reap.
- Serial port lease: Linux inherited fd/TIOCEXCL; Windows handle ownership; корректный stop/release.
- Симуляторы BACnet и Modbus для двусторонней проверки: device→Rust→tree и authorized tree→Rust→device.

## Не входит
- C worker не владеет историей/WAL, deployment policy или canonical engineering database.
- Никакого обхода Supervisor, lease, fencing или command authorization.
- Не переносить protocol runtime в Python или браузер.

## Последовательность
1. Проверить текущие worker IPC/lifecycle ADR и код до изменения.
2. Зафиксировать общие protocol-neutral contracts.
3. Поднять BACnet/IP и Modbus TCP с симуляторами и интеграционными тестами.
4. Отдельно реализовать MS/TP и RTU с проверкой реального владения портом.
5. Проверить fault injection: crash, timeout, duplicate/stale generation, revoke, restart.
6. Проверить Linux и Windows CI; документировать аппаратные тесты отдельно от simulator tests.

## Критерии готовности
- Worker не может самостоятельно стартовать/активироваться в обход Supervisor.
- Старое поколение не может публиковать данные/команды после fencing.
- Stop гарантирует завершение процесса и освобождение ресурса.
- Read/write проверены на симуляторе; физическое оборудование отмечено отдельно.
- Никакие simulator tests не выдаются за hardware certification.

## Источники
- docs/NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md
- docs/NIAGARA_MODULE_EVIDENCE_REGISTER_RU.md
- ADR_CRITICAL_RUNTIME_DATA_PLANE_RU.md и действующие Worker/Supervisor ADR.
- Niagara evidence: driver-rt/ux/wb, niagaraDriver-rt/wb, fox-rt, niagaraVirtual-rt/wb.
- Niagara driver manifests не заменяют спецификации BACnet/Modbus; protocol conformance проверять по соответствующим стандартам и тестам.
