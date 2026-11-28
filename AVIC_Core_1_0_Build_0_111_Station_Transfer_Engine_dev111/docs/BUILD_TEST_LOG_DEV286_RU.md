# AVIC Core 1.0 — DEV286: C-only protocol enforcement and reliability baseline

Дата: 28.11.2026  
Ветка: `drivers/c-only-enforcement-dev286`  
База: DEV285 `55d91712fa764e3b7ee425dba413ce466846e5b6`

## Цель

Устранить неоднократно возникающее архитектурное расхождение: все протокольные драйверы AVIC реализуются на C, кроме KNX, который использует Python/xknx. Rust разрешён только для инфраструктуры процесса/IPC/supervision, но не для реализации полевого протокола.

## Изменения в коде

- Modbus TCP: значение engine по умолчанию изменено на C; Python и Rust варианты отклоняются; путь Python ModbusTcpClient удалён из Driver Manager.
- Modbus RTU: сохранён обязательный libmodbus C Worker.
- BACnet/IP: значение engine по умолчанию C; Python и Rust варианты отклоняются; legacy Python BACnet client больше не выбирается через Driver Manager.
- MQTT: значение engine по умолчанию C; Python Paho protocol path удалён из Driver Manager; пока поддерживается только фактически реализованный C Worker профиль MQTT 3.1.1 без TLS.
- KNX: единственный разрешённый Python/xknx протокольный Worker; Rust-вариант отклоняется.
- Каталог драйверов отражает C-only список для Modbus/BACnet/MQTT и Python-only для KNX.
- Исправлено расхождение каталога MQTT: теперь он рекламирует только MQTT 3.1.1 по TCP; MQTT 5.0 и TLS явно указаны как неподдерживаемые до реализации в C Worker.
- Усилен архитектурный тест: проверяется фактический результат `DriverManagerService.catalog()`, а не локальный тестовый словарь; добавлен запрет Rust для MQTT.
- Добавлен regression guard, который отклоняет попытки включить Python/Rust protocol engines для не-KNX драйверов.

## Архитектурные требования, закреплённые в документации

- C-only policy для BACnet, Modbus, MQTT, OPC UA, Siemens S7, Wired M-Bus, Trend proprietary/vCNC и будущих драйверов.
- KNX — единственное исключение (Python/xknx).
- Никакого автоматического fallback при отсутствии C Worker: fail closed.
- Уроки Siemens/Tridium: разделение Device/Transport/Worker/Station recovery; изоляция отказа одного устройства; reconnect без рестарта процесса при обычной потере связи; watchdog по прогрессу, а не только process-alive; generation fencing; bounded restart/backoff/circuit breaker; сохранение состояния Point Runtime; никакого небезопасного повтора команд; эксклюзивное владение ресурсами до подтверждённого завершения старого процесса.
- Локальные interlocks и автономная логика контроллера остаются основой безопасного состояния; рестарт SCADA не заменяет их.

## Ограничения и незакрытая работа

- Legacy Python-модули адаптеров могут ещё физически присутствовать в дереве исходников и использоваться старыми тестами/инструментами. DEV286 удаляет их из рабочих путей Driver Manager, но не заявляет, что весь репозиторий уже очищен от всех исторических файлов и зависимостей.
- OPC UA и Siemens S7 ещё не имеют завершённых C Workers. C-only policy запрещает подменять их Python/Rust реализациями; до готовности C Worker драйвер должен оставаться недоступным, а не переключаться на другой язык.
- MQTT C Worker пока ограничен MQTT 3.1.1 без TLS; это не повод возвращать Python fallback.
- Нельзя объявлять аппаратную готовность по результатам CI без испытаний на реальных контроллерах.

## Проверки

- Добавлен `tests/test_driver_language_policy_dev286.py`.
- CI исходного commit DEV286 оставался в состоянии pending; после последующих исправлений требуется дождаться нового CI для актуального HEAD.
- Локальные тесты в этой сессии не выполнялись.
- Статус: изменения отправлены в ветку, ожидают CI; промышленная приёмка не заявляется.


## Дополнительная проверка CI и исправления после первого прогона

Первый завершённый набор Linux Python jobs показал 5 ошибок (31 573 passed, 16 skipped на Python 3.12/3.13; Python 3.11 также выявил те же 5 ошибок). Нативные Modbus jobs Linux, Windows UCRT64 и ASan падали на одном и том же устаревшем assertion в тесте менеджера: тест пытался monkeypatch-ить `ModbusTcpClient`, которого больше нет в `DriverManager`. Сборка самого C Worker проходила.

Выявленные причины и изменения:
- `tests/test_c_modbus_worker_dev223.py`: тест теперь проверяет, что менеджер не экспортирует Python `ModbusTcpClient`, вместо обращения к удалённому символу.
- `tests/test_network_api_dev27.py`: ожидание каталога Modbus TCP приведено к обязательному `['c']`.
- `tests/test_mqtt_runtime_dev223.py`: старый тест успешного Python/Paho TLS runtime заменён проверкой fail-closed поведения MQTT C Worker, пока безопасная передача TLS credentials не реализована.
- `avic_core/application/container.py`: удалён устаревший параметр `rust_worker_command` и вызов несуществующего Rust protocol registration API; остаётся только регистрация C Worker.
- `tests/test_rust_driver_manager_dev219.py`: старые позитивные тесты Rust Modbus backend заменены негативными проверками запрета Rust protocol engine и отсутствия Rust registration API.

Это исправление устаревших ожиданий и интерфейсных хвостов; Python/Rust fallback не возвращён.

## Статус повторного CI

Исправления отправлены в PR #21. Для актуального HEAD `6628026c7382060f7a62b9f00de7a72291fc73f1` GitHub ещё не показывал новый набор check-runs при последней проверке. Предыдущий run `46179878721` относится к старому HEAD и не может считаться подтверждением исправлений. Поэтому DEV286 остаётся Draft, CI для актуального HEAD не подтверждён, локальные тесты не выполнялись.


## Дополнительная регрессия CLI

Повторный CI для commit `5b665cfe4fe87fe0a5b386888e54bbf23fbcc5af` показал, что после удаления `rust_worker_command` из `CoreApplication` остался устаревший вызов в `avic_core/__main__.py`. Ошибка проявлялась в `tests/test_cli_smoke.py` на Ubuntu Python 3.11/3.12/3.13. Исправлено: CLI теперь принимает `--c-worker` и передаёт `c_worker_command` в CoreApplication. Старый параметр `--rust-worker` удалён. Новая проверка CI для актуального HEAD `fe2860752a428ff2ac39893a804012b6de27a189` ещё не завершена; прежний run не считается подтверждением исправления.
