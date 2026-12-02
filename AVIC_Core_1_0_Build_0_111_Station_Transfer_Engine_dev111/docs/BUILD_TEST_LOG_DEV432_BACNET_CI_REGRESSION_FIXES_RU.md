# DEV432 — исправление CI регрессий BACnet C Workers (2026-12-02)

- BACnet/IP: удалён неиспользуемый параметр worker из do_discover и обновлён единственный вызов. Поведение discovery не меняется; устраняется -Werror build failure на Linux/Windows.
- BACnet MS/TP config test: boundary case remote_station_mac=0 теперь одновременно задаёт station_mac=1 при max_master=1. Тест проверяет нулевой remote MAC, а не нарушает независимое правило station_mac <= max_master.
- BACnet MS/TP FSM test: ожидание outbound_frame_type исправлено на DATA_EXPECTING_REPLY. FSM сохраняет тип queued frame согласно DEV427/DEV431; старое ожидание UNKNOWN противоречило уже принятому контракту.
- Это коррекция compile/test fixtures, не расширение эксплуатационных возможностей. Не добавляет UART/RS-485 HAL, Rust Serial Lease, Supervisor lifecycle, Data Plane или hardware acceptance.
- Exact-head CI должен быть запущен после commit. До завершения Linux/Windows jobs результаты не считаются passed.
- PR #124 остаётся Draft; BACnet/IP и MS/TP остаются NOT ACCEPTED / NOT OPERATIONAL.
