# DEV545 — Windows Security Primitives & ACL Validator

Дата: 2026-12-03  
PR: #145  
Ветка: `work/bacnet-ip-rust-runtime-dev442`

## Объём реализации

В `rust/avic-system-runtime/src/station_artifact_resolver.rs` добавлен изолированный модуль `windows_trust_io`. Он не подключает Windows resolver к файловой системе и не снимает fail-closed заглушку.

Реализовано:

- RAII-владение native HANDLE, Win32 HANDLE и Security Descriptor; освобождение HANDLE через `CloseHandle`, descriptor через `LocalFree`.
- Выделение буфера TokenUser с выравниванием по `usize`, ограничением размера и проверкой SID pointer внутри возвращённого буфера.
- Проверка SID revision, числа sub-authorities и полного размера SID до `IsValidSid`, `GetLengthSid` и `EqualSid`.
- Получение LocalSystem, Builtin Administrators, Builtin Users и Everyone SID через `CreateWellKnownSid`.
- `verify_handle_security`: проверка владельца объекта относительно SID текущего процесса, получение DACL через `GetSecurityInfo`, отказ для NULL/пустого DACL.
- Ограниченный разбор ACE: проверка границ заголовка и `AceSize`, проверка SID внутри ACE, отказ для неизвестных ACE types, проверка canonical order (explicit DENY → explicit ALLOW → inherited DENY → inherited ALLOW).
- Нормализация generic file rights через `MapGenericMask`; отказ, если Users или Everyone получают write/delete/DACL/owner права.
- Windows unit-test source: SID truncation/count, noncanonical ACE order, truncated ACE, unknown ACE type, GENERIC_WRITE/GENERIC_ALL для broad principals, валидный owner SID и положительный read-only service DACL.

## Fail-closed граница

Следующие элементы намеренно не реализованы в этом коммите:

- handle-relative traversal от volume root через `NtCreateFile`;
- проверка reparse point и security на каждом компоненте пути;
- bounded read с проверкой размера до/после чтения;
- Windows resolver integration и fault injection для junction/symlink/unsafe DACL/oversized file.

`validate_trust_root_metadata` и Windows `TrustedManifestResolver::resolve` по-прежнему возвращают `windows_trust_root_handle_validation_pending`. Шаги 2 и 3 остаются отдельными этапами.

## Проверки и статус

- Исходники и тесты добавлены в PR #145.
- Локальный Windows build / `cargo test` / `rustfmt` в этой среде не запускались: Windows toolchain недоступен.
- На проверенном exact HEAD GitHub Actions `pull_request` workflow runs отсутствуют, combined status checks отсутствуют.
- **CI PASS не заявляется.**
- Шаг 1: SOURCE IMPLEMENTED; Windows COMPILE/TEST NOT VERIFIED; ACCEPTANCE PENDING.

## Критерий закрытия DEV545

Шаг 1 считается принятым только после успешной Windows-сборки и выполнения Windows unit tests на exact PR HEAD, включая положительный DACL test и все отрицательные ACL/SID cases. До этого Windows resolver остаётся fail-closed.
