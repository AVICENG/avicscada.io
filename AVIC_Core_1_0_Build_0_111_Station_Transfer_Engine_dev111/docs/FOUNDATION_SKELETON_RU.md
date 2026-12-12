# AVIC Foundation Skeleton — инженерный каркас

**Ветка:** `feat/avic-foundation-skeleton`  
**Назначение:** заложить основу Rust-слоёв до наращивания протокольных и пользовательских функций.

## Что добавлено

- Rust workspace с единым edition/lint policy.
- `avic-engineering-core`: канонические Object ID и базовая иерархия Project → Station → Network → Driver → Controller → Point.
- `avic-station-runtime`: единое состояние точек, quality, timestamp, sequence и fencing по generation; устаревшие сообщения отвергаются.
- `avic-supervisor`: state machine регистрации, запуска, READY, остановки и подтверждения остановки C worker; сообщения старого generation не принимаются.
- Linux + Windows CI: форматирование, unit tests и Clippy для workspace.

## Границы этого этапа

Это фундаментальные контракты и unit-tested state machines, а не законченный SCADA runtime. Пока не реализованы OS process adapters, IPC transport, persistence, FBD scheduler/compiler, HTTP Engineering API, реальный BACnet/Modbus I/O и браузерный end-to-end сценарий. Эти части будут добавляться поверх зафиксированных интерфейсов отдельными вертикальными слоями.

Существующий `avic-security-core` намеренно не включён в workspace до отдельной проверки его зависимостей и Windows fail-closed persistence. Это не означает завершённую security интеграцию.

## Архитектурное правило

Workbench HTML/JavaScript не владеет моделью или runtime state. Rust остаётся единственным владельцем инженерной модели, состояния точек, worker lifecycle и будущего command ownership. C workers выполняют только протокольный I/O. Любая команда к оборудованию будет добавлена отдельным fail-closed путём с authority, lease, priority arbitration, generation fencing, interlocks и readback.

## Сопоставление с Niagara 5

Скелет задаёт основу единой объектной иерархии и разделение Workbench / engineering model / station runtime / protocol driver. Это не заявление о функциональном паритете. Графика, FBD, alarms, history, schedules, users, licensing, deployment, redundancy и JACE parity остаются отдельными строками master compliance matrix до реализации и acceptance.