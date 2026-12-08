# AVIC Engineering Host — composition root (первый этап)

## Назначение

`avic-engineering-host` — Rust composition root для read-only HTTP Workbench API. Он устраняет необходимость собирать API вручную из тестовых helper-функций и закрепляет обязательный порядок старта:

1. Проверить адрес привязки: только loopback.
2. Открыть `TransactionalEngineeringStore`.
3. Проверить целостность журнала и ресурсов.
4. Загрузить и декодировать текущий единый снимок Project + Station + FBD Bindings через переданный `BlockTypeRegistry`.
5. Отказаться от запуска, если подтверждённого снимка нет или он повреждён.
6. Собрать API с тем же Transactional Store и управляемым реестром живых Station Runtime clients.
7. На каждом HTTP-запросе получить `EngineeringPrincipal` только от внедрённого доверенного `EngineeringAuthenticator`. API продолжает проверять scope и project grants.

## Границы безопасности

- Host не принимает identity, роли или project grants из произвольных HTTP headers без проверки доверенным адаптером аутентификации.
- `EngineeringAuthenticator` обязан проверять подпись, срок действия, audience, отзыв сессии и права пользователя. Реализация конкретного корпоративного/session provider — отдельная интеграция; интерфейс сам по себе не является готовой аутентификацией.
- Host слушает только loopback. Удалённый доступ должен идти через отдельно настроенный TLS reverse proxy. Прямой plaintext bind на LAN/WAN запрещён.
- API остаётся read-only: этот Host не добавляет обходов Command Gateway/Engine.
- При ошибке проверки Store Host не открывает listener и не переключается на Legacy Store.

## Границы жизненного цикла

Этот crate пока не является полным Supervisor/Station deployment manager:
- он не запускает C Workers;
- не активирует Station Artifact;
- не создаёт Station Runtime Node автоматически;
- не делает Deployment Stage/Activate;
- не реализует готовый пользовательский login/session provider.

`RuntimeStationRegistry` предоставляется lifecycle owner-у как handle. Runtime может быть опубликован в API только после того, как отдельный owner проверил deployment identity и generation и зарегистрировал работающий Node.

## Сверка с Niagara 5

Это соответствует разделению engineering/workbench services и работающего Station Runtime: HTTP слой читает согласованную инженерную модель, а значения Runtime поступают отдельным живым каналом. Внутреннее устройство Niagara не копируется; фиксируется только архитектурное разделение и lifecycle ownership.

## Критерии готовности этого этапа

- Windows и Linux: форматирование, unit tests и Clippy для `avic-engineering-host`.
- Тест отказа старта при пустом Transactional Store.
- Тест запрета non-loopback listener.
- Следующий этап: реальный auth/session adapter, затем lifecycle composition для deployment и Station Runtime. До этого Workbench Host не объявляется готовым к удалённой промышленной эксплуатации.
