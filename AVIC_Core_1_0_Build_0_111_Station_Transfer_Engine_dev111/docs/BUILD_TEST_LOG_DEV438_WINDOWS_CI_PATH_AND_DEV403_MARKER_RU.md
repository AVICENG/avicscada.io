# DEV438 — точный путь MSYS2 на Windows CI и marker DEV403 (2026-12-02)

- Architecture Gate на HEAD bd78c8c выявил единственный отсутствующий marker DEV403: буквальная строка `Windows и Linux`. В DEV403 добавлено явное требование обеих целевых ОС с оговоркой, что это не аппаратная приёмка и не claim готовности.
- Modbus Windows CI остановился не на DLL worker, а на диагностическом шаге DEV437: setup-msys2 размещает toolchain под `$env:RUNNER_TEMP\msys64\ucrt64\bin` (в логах фактический путь `D:\a\_temp\msys64\ucrt64\bin`), а workflow ошибочно ссылался на `C:\msys64\...`. Из-за этого objdump не запускался.
- Исправлены оба пути: PATH для последующих PowerShell steps и objdump dependency inspection используют RUNNER_TEMP. Теперь CI сможет вывести реальные DLL imports; после этого отдельно проверяется запуск worker subprocess из Python.
- Это исправление CI диагностического пути, не доказательство отсутствия runtime DLL и не решение packaging. Exact-head Windows regression ещё должен пройти.
