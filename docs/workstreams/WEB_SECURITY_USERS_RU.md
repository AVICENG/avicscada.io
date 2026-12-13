# Рабочее направление: Web, безопасность, пользователи и роли

## Цель
Создать защищённый web/operator access layer AVIC: login/session, users/roles/permissions, опубликованные страницы и безопасные сервисные API, без постоянного master/developer backdoor.

## Область работ
- Authentication/session lifecycle, logout, expiry, password policy и secure credential storage.
- RBAC: users, roles, permission matrix, least privilege, audit of security-sensitive actions.
- CSRF protection, origin/session checks, secure transport configuration.
- Published operator pages и ограниченные действия оператора.
- Login/session APIs для HTML5 Workbench и runtime pages.
- Offline Host-ID signed licensing integration: entitlement, point limits, installation binding, validation and revocation behavior — в координации с существующими licensing ADR.
- Break-glass процедура с аудитом и ограниченным временем; не постоянный обход авторизации.

## Не входит
- Не вводить неподтверждённые имена Niagara модулей вроде user-rt/user-wb.
- Не считать manifest web-rt доказательством конкретной криптографии или полного session/CSRF контракта.
- Не хранить секреты в браузере и не разрешать UI принимать решение об авторизации.
- Python не добавлять.

## Архитектурные владельцы
Rust server/gateway владеет authentication, authorization, session, CSRF, licensing enforcement и audit. HTML/JS только отображает разрешённые функции и запрашивает действия.

## Последовательность
1. Сверить существующие security/licensing ADR и код; не создавать параллельную систему.
2. Зафиксировать threat model и permission matrix.
3. Реализовать login/session и negative tests.
4. Реализовать RBAC и audit.
5. Подключить published pages и command authorization.
6. Проверить offline license/Host-ID flow и отказоустойчивость.

## Критерии готовности
- Нет постоянного master/developer backdoor.
- Сервер проверяет каждое защищённое действие; UI не является security boundary.
- CSRF/session/expiry/role escalation проверены negative tests.
- Лицензия привязана к Host-ID и проверяется offline по утверждённой схеме.
- Security-sensitive события аудируются; Linux/Windows CI зелёный.

## Источники
- docs/NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md
- docs/NIAGARA_MODULE_EVIDENCE_REGISTER_RU.md
- Действующие security, licensing и gateway ADR.
- Niagara evidence: web-rt, webEditors-ux, bajaux-rt, bajaux-ux.
- Точные user/role module filenames не подтверждены; webEditors-ux содержит редакторы User/Role, web-rt — web/auth evidence.
