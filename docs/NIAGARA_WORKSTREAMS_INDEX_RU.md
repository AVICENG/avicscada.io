# Реестр рабочих направлений AVIC на основе Niagara

Все направления ниже ответвлены от общей архитектурной ветки `work/niagara5-derived-avic-v1`. Каждая подветка содержит собственный документ: цель, область работ, границы ответственности, последовательность реализации, критерии готовности и источники.

| Направление | Ветка | Рабочий документ |
|---|---|---|
| FBD и управление | `work/niagara-fbd-control` | [FBD_CONTROL_RU.md](https://github.com/AVICENG/avicscada.io/blob/work/niagara-fbd-control/docs/workstreams/FBD_CONTROL_RU.md) |
| Графика и мнемосхемы | `work/niagara-graphics-mnemoschemes` | [GRAPHICS_MNEMOSCHEMES_RU.md](https://github.com/AVICENG/avicscada.io/blob/work/niagara-graphics-mnemoschemes/docs/workstreams/GRAPHICS_MNEMOSCHEMES_RU.md) |
| Драйверы и сеть | `work/niagara-drivers-network` | [DRIVERS_NETWORK_RU.md](https://github.com/AVICENG/avicscada.io/blob/work/niagara-drivers-network/docs/workstreams/DRIVERS_NETWORK_RU.md) |
| История, аварии, расписания | `work/niagara-history-alarms-schedules` | [HISTORY_ALARMS_SCHEDULES_RU.md](https://github.com/AVICENG/avicscada.io/blob/work/niagara-history-alarms-schedules/docs/workstreams/HISTORY_ALARMS_SCHEDULES_RU.md) |
| Web, безопасность, пользователи | `work/niagara-web-security-users` | [WEB_SECURITY_USERS_RU.md](https://github.com/AVICENG/avicscada.io/blob/work/niagara-web-security-users/docs/workstreams/WEB_SECURITY_USERS_RU.md) |
| HTML5 Workbench | `work/niagara-workbench-html5` | [WORKBENCH_HTML5_RU.md](https://github.com/AVICENG/avicscada.io/blob/work/niagara-workbench-html5/docs/workstreams/WORKBENCH_HTML5_RU.md) |

## Общие правила интеграции

1. Общая архитектурная база — `work/niagara5-derived-avic-v1`; изменения из подветок возвращаются через отдельные PR.
2. До реализации сверять действующие ADR, canonical model и границы Rust/C/HTML.
3. Не дублировать владельцев данных и не обходить Rust Supervisor, leases, fencing, command authorization или Station Runtime.
4. Не переносить Python UI/runtime и не добавлять Python artifacts.
5. Документация и манифесты не повышают readiness. Готовность подтверждается только реализованным кодом и проверками.
6. Для merge требуются точный SHA, Linux/Windows проверки fmt/test/clippy и обязательные architecture gates.
7. Niagara manifests — evidence реестра классов/зависимостей, но не полная спецификация алгоритмов, портов или протоколов. Отделять подтверждённое от AVIC-native проектных решений.

## Интеграционная последовательность

- Согласовать общие Rust contracts и API.
- Разрабатывать подсистемы независимо, небольшими PR.
- Интегрировать сначала runtime/data contracts, затем UI consumers.
- Проверить сквозные сценарии: device → point tree → FBD → command → graphics page; history/alarm/schedule; user/role authorization.
- Обновлять единую Niagara 5 ↔ AVIC compliance matrix только по проверенным доказательствам.
