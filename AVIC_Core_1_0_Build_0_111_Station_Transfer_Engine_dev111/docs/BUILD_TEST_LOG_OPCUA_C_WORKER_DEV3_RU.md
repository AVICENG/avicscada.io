# OPC UA C Worker — DEV3 strict configuration and binding admission

Статус: **SOURCE IMPLEMENTED / NOT BUILD-VERIFIED / NOT CI-ACCEPTED**.

## Реализовано

1. Добавлена схема `native-workers/opcua-c-worker/schema/opcua-worker-config-v1.schema.json`.
2. В C Worker добавлена runtime-валидация:
   - только известные ключи конфигурации;
   - только `opc.tcp://` endpoint с корректным authority/port;
   - application URI с `urn:` префиксом;
   - allowlist трёх защищённых SecurityPolicy;
   - только `Sign` или `SignAndEncrypt`;
   - запрет SecurityPolicy None и неизвестных политик;
   - ограниченные opaque reference strings для trust/client identity;
   - максимум 4096 bindings;
   - уникальный `point_id`;
   - namespace URI обязателен;
   - identifier type: numeric/string/guid/opaque;
   - Numeric NodeId проверяется на UInt32 overflow;
   - attribute_id пока только 13 (Value);
   - обязательные bounded resource limits с диапазонами.
3. IPC lifecycle test теперь использует полноценный config fixture с point binding и лимитами и отдельно проверяет отказ на SecurityPolicy None с correlation ID.
4. Конфигурация не принимает private key, пароль, токен или файловые пути.

## Ограничения, которые нельзя маскировать

- Schema/runtime validation пока не заменяет проверку доверенного источника конфигурации Host.
- `server_trust_ref` и `client_identity_ref` — только opaque identifiers в протоколе конфигурации. Реального Host credential broker / ACL-protected handle transfer / credential lease в Rust Host ещё нет.
- Opaque NodeId value пока проверяется по длине; строгая Base64 decode/round-trip будет добавлена в UA binding layer DEV4.
- Namespace URI ещё не разрешается в текущий namespace index сервера: это обязанность Session/Binding layer DEV4.
- Нет SecureChannel/Session, Browse/Read, Subscriptions или телеметрии.
- `start` остаётся fail-closed с `OPCUA_ENGINE_NOT_LINKED`.

## Проверки

- Исходники и тест обновлены в ветке `work/opcua-c-worker-dev1`.
- CMake configure/build/CTest здесь не запускались.
- Linux: **NOT YET CI-ACCEPTED**.
- Windows: **NOT YET CI-ACCEPTED**.
- Hardware OPC UA server: не проверялся.

## Следующий этап

DEV4 — credential handoff ADR + Rust Host interface contract (без отправки секрета через argv/env/JSON), затем open62541 secure session adapter с реальным сертификатным материалом, namespace URI resolution и bounded Read/Browse. Пока Rust Host не выдаёт аутентифицированный credential lease, production connect должен оставаться заблокированным.
