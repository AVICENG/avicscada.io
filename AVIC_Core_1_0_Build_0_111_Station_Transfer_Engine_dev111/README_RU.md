# AVIC Core — актуальное состояние платформы

**Целевая платформа:** Rust Engineering Core + Rust Supervisor + Rust Station Runtime + C Protocol Workers + HTML/CSS/JavaScript Engineering Workbench.

Старые DEV-сборки, их установочные инструкции и результаты прежних проверок относятся к истории разработки. Они не являются способом сборки или запуска текущей платформы.

## Подтверждённое состояние репозитория

- В текущем дереве main нет Python-исходников, bytecode, wheel-пакетов и Python package manifests.
- Удалены старые сгенерированные копии build/lib и контрольные суммы Python wheel.
- Rust Security Core пока представлен отдельным начальным слоем безопасности. Полноценный Engineering Core ещё предстоит реализовать.
- Существующий HTML Workbench — исходная legacy-оболочка, а не завершённый Niagara-aligned интерфейс.
- Промышленная готовность не заявляется.

## Документы целевой платформы

- docs/ARCHITECTURE_RU.md — архитектура, границы ответственности и владение.
- docs/BUILD_NEXT_RU.md — очередность реализации и критерии приёмки.
- docs/ENGINEERING_WORKBENCH_RU.md — переход на новый HTML/JS Workbench.
- docs/STATION_TRANSFER_DEV111_RU.md — целевая семантика переноса Station.
- docs/DEPLOYMENT_MANAGER_DEV110_RU.md — целевая семантика deployment.

## Сборка

Сборка и acceptance должны выполняться из Rust workspace. Поддержка Windows обязательна; Linux проверяется отдельно. До успешного прохождения CI на обеих ОС код не получает статус accepted.
