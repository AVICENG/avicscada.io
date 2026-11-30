# DEV342 — журнал архитектурного аудита AVIC Station

Дата: 2026-11-30  
Тип работы: аудит существующего кода и фиксация целевой архитектуры. Код исполнения не менялся.

## Объём аудита
Проверены исходники и документация в main:
- FBD Studio persistence/compiler;
- FBD Core / FBDExecutionService;
- Point Runtime и его контракт;
- Station domain model и RuntimeManager;
- DeploymentManager;
- build docs DEV62, DEV95, DEV97, DEV102, DEV103;
- параллельно проверена актуальная цепочка PR Rust Supervisor #64/#72/#73.

## Подтверждённые результаты
- FBD Studio хранит authoring graph отдельно от executable Core FBD.
- Компилятор Studio -> Core FBD поддерживает ограниченный набор блоков.
- Python FBDExecutionService выполняет циклы отдельными потоками на стратегию; интервал 100..60000 ms.
- FBD outputs публикуются в виртуальные read-only FBDExposedPoint.
- Путь не вызывает field driver и не отправляет физические команды.
- Физический Command Manager/write path в контракте DEV85 обозначен как будущая отдельная функция.
- Station model минимальна и ещё не содержит полноценного host/deployment/runtime profile.
- DeploymentManager поддерживает переносимый пакет и staging, но не является завершённой системой distributed station activation/rollback.
- В проверенных путях main Rust FBD Runtime не обнаружен.

## CI / проверка
- Это документальный аудит GitHub main; локальные тесты не запускались.
- PR #72 Rust Supervisor CI: Linux и Windows jobs завершились success на SHA c53b80386c19dd7e56ec05f699ae529f7081544e.
- PR #73 Rust Supervisor CI: Linux и Windows jobs завершились success на SHA ecc0f7b368de3d171cd6c41f4b7a2f63f0ef0ed7.
- Core CI PR #72/#73 на момент проверки ещё выполнялся.
- PR #64 на SHA b6571e7c6c8da947ebe62e48ce3d01a7ccfa747d4 не вернул workflow run в выборке; его итог не заявляется.
- PR #64/#72/#73 остаются отдельной цепочкой Runtime Host; этот документальный PR не меняет их базы и не сливает их.

## Решение
Зафиксировать единый Station Architecture: один Station application model, единый канонический FBD IR и единый Rust FBD Runtime для server и controller targets. Python остаётся engineering/control plane и reference simulator на переходном этапе. Rust Supervisor остаётся process supervisor, не FBD engine.

## Ограничения
DEV342 — architecture contract, не реализация Station Runtime, FBD IR, deployment protocol, Controller Agent или field write. Все эти этапы требуют отдельных PR и приёмочных испытаний.


## Архитектурное уточнение по единственному владельцу исполнения

После дополнительной проверки границы Python/Rust уточнены в ADR:
- Rust — единственный production owner циклов, планирования, межграфовой координации, Point/Signal Runtime, quality propagation, stateful state, command ownership и локального восстановления.
- Python — engineering/administrative control plane: UI/API, authoring, persistence, RBAC, licensing, audit, approvals, подготовка и отправка deployment.
- Запрещены постоянный dual-runtime, разделение одной FBD-цепочки между Python/Rust и автоматический fallback на Python.
- Python execution допускается только как offline engineering simulation/test oracle на переходном этапе. Оно не управляет production equipment.
- Миграция выполняется replace-before-enable: сначала полный Rust контракт и offline differential tests, затем перевод Station целиком, затем отключение production Python FBD path.
- Если Rust Runtime отсутствует/несовместим, deployment не активируется; незаметного переключения на Python нет.

Это уточнение устраняет двусмысленность первоначальной формулировки «Python reference simulator» и является обязательным ограничением для DEV343+.
