# DEV420b — compile-safe regression correction

Исправлены два дефекта в DEV420 regression source перед учётом CI:
- C source теперь содержит обычные переводы строк в broadcast DER branch/test (не буквальные escape-последовательности).
- Boundary test для максимального Tusage_timeout использует 35 ms, а не прежнее значение 100 ms.

Статус: source correction committed; exact-head CI ожидается. Не засчитывать тесты как passed до CI.
