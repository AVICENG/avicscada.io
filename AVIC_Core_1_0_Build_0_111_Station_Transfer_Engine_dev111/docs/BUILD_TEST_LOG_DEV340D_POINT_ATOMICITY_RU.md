# DEV340-D — атомарность публикации Point Runtime

Дата: 30.11.2026  
Статус: исправление и усиленный регрессионный тест внесены в ветку `runtime/host-control-command-queue-dev340d-final-v4`; повторный CI ожидается. До завершения CI и анализа всех платформ исправление не считается принятым.

## Причина

На полном Core CI (Python 3.13 / Ubuntu) тест `test_managed_bacnet_point_flows_through_fbd_to_published_fan_page` завершился ошибкой. В логах зафиксировано:

- точка имела версию 3, а параллельная операция пыталась сохранить ожидаемую версию 2;
- `ConcurrencyConflict` был преобразован в `BAD_COMMUNICATION`;
- FBD корректно отказался принимать сигнал с BAD quality;
- результат CI: 31 563 passed, 1 failed, 21 skipped.

Это гонка read-modify-write на одной записи Point между независимыми путями обновления. Проверка optimistic concurrency и fail-closed поведение качества не ослаблялись.

## Изменения

- `PointRuntimeService` выполняет чтение точки, проверку владельца/станции, проверку timestamp, изменение и сохранение в одной транзакции SQLite `BEGIN IMMEDIATE`.
- Чтение Point, Device, DriverInstance и LogicDocument выполняется через ту же транзакцию, чтобы версия и ownership checks относились к одному сериализованному состоянию.
- Обновлены physical publish, mark_quality, FBD publish и mark_fbd_quality.
- Subscriber callbacks остаются вне транзакции и вне критической секции записи.
- Регрессионный тест усилен: два независимых `SQLiteRepository` используют отдельные соединения и отдельные Python locks к одному файлу БД; два `PointRuntimeService` одновременно стартуют операции через barrier до входа в сервисы. Это проверяет сериализацию на уровне SQLite `BEGIN IMMEDIATE`, а не случайно синхронизирует чтения внутри транзакции.
- Удалён прежний тестовый hook, который ожидал чтение без connection и фактически не срабатывал после переноса чтения внутрь транзакции.

## Архитектурная сверка

- Это временное исправление существующего Python Point Runtime, а не объявление его целевым production owner.
- По DEV342 authoritative production Point/Signal Runtime остаётся обязанностью Rust Station Runtime.
- Rust Supervisor не становится владельцем значений/качества точек и не проксирует горячий Data Plane.
- Изменение ограничено атомарностью переходного legacy пути; ownership и межкомпонентные контракты не меняются.

## Проверки

- Изменения опубликованы в PR #72, ветка `runtime/host-control-command-queue-dev340d-final-v4`.
- Усиленный regression test добавлен; новый CI должен подтвердить его выполнение.
- На момент обновления записи повторный Linux/Windows Core CI ещё не завершён; локальный запуск в этой записи не заявляется.
- Не допускается изменение теста DEV196 с целью принять BAD_COMMUNICATION как успешный результат.

## Границы

Это исправление атомарности переходного Python Point Runtime, а не перенос Point Runtime в Rust Station Runtime. Целевым владельцем production Point/Signal Runtime остаётся Rust Station Runtime по DEV342. Rust Supervisor не должен становиться владельцем значений/качества точек.
