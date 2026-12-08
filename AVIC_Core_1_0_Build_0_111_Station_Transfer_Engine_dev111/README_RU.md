# AVIC Core — актуальное состояние платформы

**Целевая платформа:** Rust Engineering Core + Rust Supervisor + Rust Station Runtime + C Protocol Workers + HTML/CSS/JavaScript Engineering Workbench.

Исторические DEV-сборки не являются текущей платформой, способом её сборки или запуска.

## Подтверждённое состояние репозитория

- Rust Security Core представлен начальным отдельным слоем безопасности. Полноценный Engineering Core ещё предстоит реализовать.
- HTML Workbench — исходная основа нового Niagara-aligned интерфейса, а не завершённый Workbench.
- В репозитории есть начальные C worker contracts и тестовые срезы; полнота протокольных драйверов и сквозная интеграция требуют отдельной проверки.
- Промышленная готовность не заявляется.

## Документы целевой платформы

- docs/ARCHITECTURE_RU.md — архитектура, границы ответственности и владение.
- docs/BUILD_NEXT_RU.md — очередность реализации и критерии приёмки.
- docs/MASTER_NIAGARA5_COMPLIANCE_MATRIX_RU.md — единая доказательная матрица Niagara 5 с readiness по 15 областям.
- docs/ENGINEERING_WORKBENCH_RU.md — требования к HTML/JS Workbench.
- docs/STATION_TRANSFER_DEV111_RU.md — целевая семантика переноса Station.
- docs/DEPLOYMENT_MANAGER_DEV110_RU.md — целевая семантика deployment.

## Сборка

В текущем main Cargo workspace ещё не обнаружен. До его появления и успешного прохождения Rust CI на Windows и Linux Rust-код не считается собранным или accepted.
