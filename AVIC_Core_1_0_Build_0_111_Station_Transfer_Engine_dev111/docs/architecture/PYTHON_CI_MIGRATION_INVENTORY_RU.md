# Инвентаризация Python-зависимостей CI для полного удаления Python

**Ветка:** `feat/rust-station-acquisition-scheduler-v1`. **Назначение:** зафиксировать остаточные Python execution paths в CI; это не означает, что их уже можно удалить.

## Результат сканирования workflow

Проверены все 10 текущих workflow-файлов. Python execution/setup обнаружен в 6 workflow. Три вспомогательных вызова `python -c` для чтения `cargo metadata` уже заменены на `jq` в:
- `.github/workflows/rust-supervisor-ci.yml`
- `.github/workflows/modbus-c-workers-ci.yml`
- `.github/workflows/avic-core-ci.yml`

Rust Supervisor CI теперь не требует Python для определения Cargo target directory.

## Остаточные Python CI пути

### `.github/workflows/architecture-gate.yml`
- L31: `python - <<'PY'`
- L306: `"Serial Lease — ресурс Supervisor, а не Python",`
- L455: `print("Worker Data Plane must enforce KNX as a C Worker with no Python/xknx fallback")`
- L457: `if "KNX Python Adapter Host" in data_plane_adr or "KNX/xknx — единственное исключение по языку" in data_plane_adr:`
- L458: `print("Obsolete KNX Python exception remains in Worker Data Plane policy")`
- L500: `"Python/.NET/Rust",`
- L796: `print("MQTT DEV267 prototype must remain disabled in Python DriverManager until Rust Supervisor and direct Station Runtime acceptance")`
- L798: `if '"knxnet-ip": self._build_knx_adapter' in driver_manager or "legacy Python/xknx adapter is NON-EXECUTING" not in driver_manager or "no fallback is permitted" not in driver_manager:`
- L799: `print("Python DriverManager must keep KNX fail-closed and must not register a Python runtime fallback")`
- L802: `print("Driver catalog still exposes legacy Python KNX or lacks the C-only disabled target")`
- L1060: `for marker in ("legacy Python Discovery", "BACnet/IP C Worker", "BACnet MS/TP C Worker", "DEV413", "Python Core only previews/imports", "NOT ACCEPTED"):`
- L1222: `"These adapters are separate from Host Control UDS/Named Pipe endpoints (Python Core → Supervisor).",`
- L1260: `"Python остаётся Engineering Plane и не запускает протокольные драйверы",`
- L1277: `"Python protocol adapters, Python Adapter Host и Python subprocess runner в production",`
- L1723: `"Python-драйверы, Python Adapter Host",`
- L1730: `"Python protocol adapters, Python Adapter Host и Python subprocess runner в production",`
- L1760: `"Проверены cold start, signed active manifest, Last-Known-Good и rollback без Python Core",`

### `.github/workflows/avic-core-ci.yml`
- L29: `name: Python ${{ matrix.python-version }} / ${{ matrix.os }}`
- L37: `python-version: ["3.11", "3.12", "3.13"]`
- L49: `- name: Set up Python`
- L50: `uses: actions/setup-python@v5`
- L52: `python-version: ${{ matrix.python-version }}`
- L58: `python -m pip install --upgrade pip`
- L59: `python -m pip install -e ".[dev]"`
- L62: `run: python -m pip check`
- L65: `run: python -m compileall -q avic_core`
- L68: `run: python -c "from pathlib import Path; Path('test-results').mkdir(exist_ok=True)"`
- L71: `run: python -m pytest -q -rs --junitxml=test-results/junit.xml`
- L77: `name: avic-test-report-${{ runner.os }}-py${{ matrix.python-version }}`
- L212: `- name: Set up Python for IPC smoke test`
- L213: `uses: actions/setup-python@v5`
- L215: `python-version: "3.12"`
- L218: `run: python -m pip install -e ".[dev]"`
- L224: `run: python -m pytest -q tests/test_c_modbus_worker_dev223.py tests/test_modbus_rtu_manager_dev250.py`
- L246: `- name: Set up Python for protocol acceptance`
- L247: `uses: actions/setup-python@v5`
- L249: `python-version: "3.12"`
- L251: `run: python -m pip install -e ".[dev]"`
- L258: `run: python -m pytest -q tests/test_c_modbus_worker_dev223.py tests/test_modbus_rtu_manager_dev250.py`
- L310: `- name: Set up Python for Windows IPC and protocol acceptance`
- L311: `uses: actions/setup-python@v5`
- L313: `python-version: "3.12"`
- L316: `run: python -m pip install -e ".[dev]"`
- L332: `python -m pytest -q tests/test_c_modbus_worker_dev223.py tests/test_modbus_rtu_manager_dev250.py`
- L360: `- name: Set up Python for BACnet simulator integration`
- L362: `uses: actions/setup-python@v5`
- L364: `python-version: "3.12"`
- L373: `python tools/bacnet_stack_server_integration.py`
- L407: `mingw-w64-ucrt-x86_64-python`
- L426: `run: python tools/bacnet_c_worker_ipc_smoke.py build/bacnet-c-worker/avic-bacnet-c-worker`
- L429: `run: python tools/bacnet_c_worker_ipc_negative_acceptance.py build/bacnet-c-worker/avic-bacnet-c-worker`
- L436: `python tools/bacnet_c_worker_simulator_integration.py`
- L442: `run: python tools/bacnet_c_worker_ipc_smoke.py build/bacnet-c-worker/avic-bacnet-c-worker.exe`
- L446: `run: python tools/bacnet_c_worker_ipc_negative_acceptance.py build/bacnet-c-worker/avic-bacnet-c-worker.exe`
- L475: `run: python tools/bacnet_c_worker_ipc_smoke.py build/bacnet-c-worker-sanitizers/avic-bacnet-c-worker`
- L480: `run: python tools/bacnet_c_worker_ipc_negative_acceptance.py build/bacnet-c-worker-sanitizers/avic-bacnet-c-worker`
- L510: `python tools/bacnet_stack_server_integration.py`
- L558: `run: python -m pip install -e ".[dev]"`
- L564: `run: python -m pytest -q tests/test_mqtt_c_worker_dev267.py`
- L585: `run: python -m pip install -e ".[dev]"`
- L607: `python -m pytest -q tests/test_mqtt_c_worker_dev267.py`
- L674: `python-version: ["3.11", "3.13"]`
- L684: `- name: Set up Python`
- L685: `uses: actions/setup-python@v5`
- L687: `python-version: ${{ matrix.python-version }}`
- L689: `- name: Install AVIC Core without protocol-specific Python S7 packages`
- L690: `run: python -m pip install -e ".[dev]"`
- L693: `run: python -m pip check`
- L696: `run: python -m pytest -q tests/test_s7_dependencies_dev226.py`

### `.github/workflows/bacnet-ip-c-worker-ci.yml`
- L93: `- name: Set up Python (CI-only acceptance harness; not production runtime)`
- L94: `uses: actions/setup-python@v5`
- L96: `python-version: "3.12"`
- L101: `python tools/bacnet_c_worker_ipc_negative_acceptance.py build/bacnet-ip-worker/avic-bacnet-c-worker${{ runner.os == 'Windows' && '.exe' || '' }}`
- L136: `python tools/bacnet_c_worker_simulator_integration.py \`

### `.github/workflows/knx-c-worker-ci.yml`
- L62: `run: python tools/knx_c_worker_smoke.py build/knx-c-worker/avic-knx-c-worker`
- L65: `run: python tools/knx_c_worker_tunnel_smoke.py build/knx-c-worker/avic-knx-c-worker`
- L73: `- name: Set up Python for Windows KNX Worker smoke test`
- L75: `uses: actions/setup-python@v5`
- L77: `python-version: '3.12'`
- L84: `python tools/knx_c_worker_smoke.py build/knx-c-worker/avic-knx-c-worker.exe`
- L85: `python tools/knx_c_worker_tunnel_smoke.py build/knx-c-worker/avic-knx-c-worker.exe`

### `.github/workflows/modbus-c-workers-ci.yml`
- L65: `- uses: actions/setup-python@v5`
- L67: `python-version: "3.12"`
- L118: `run: python -m pip install -e ".[dev]"`

### `.github/workflows/snmp-c-worker-ci.yml`
- L37: `- uses: actions/setup-python@v5`
- L39: `python-version: '3.12'`
- L46: `run: python AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/tools/snmp_c_worker_smoke.py build/snmp-c-worker/avic-snmp-c-worker`
- L49: `run: python AVIC_Core_1_0_Build_0_111_Station_Transfer_Engine_dev111/tools/snmp_c_worker_smoke.py build/snmp-c-worker/Release/avic-snmp-c-worker.exe`

## Обязательная миграция

1. `avic-core-ci.yml`: заменить основной Python matrix/pytest/compileall job на Rust Core + browser/JS tests; пока Python Core не портирован, job сохраняется как legacy regression gate.
2. Modbus/BACnet/KNX C Worker smoke и simulator harnesses: переписать на Rust integration tests либо нативные CTest executables; сохранить negative acceptance, timeout/reconnect и cross-platform coverage.
3. Architecture Gate: перенести embedded policy checks в отдельный Rust executable с теми же обязательными assertions и negative fixtures; до parity Python gate нельзя удалять.
4. SNMP C Worker smoke: перевести на CTest/Rust integration.
5. Удалить setup-python, pip installs, pytest, Python test scripts и Python build tools только после запуска новых gate на Linux и Windows и подтверждения эквивалентного покрытия.
6. Отдельно просканировать `pyproject.toml`, package metadata, installer, release, docs build, dev tools, test imports и generated build artifacts; workflow scan не является полным repo scan.

## Статус

- **IMPLEMENTED:** убраны Python JSON parsing helper calls из трёх workflow.
- **INVENTORIED:** Python CI paths по workflow.
- **NOT IMPLEMENTED:** замена Python test harnesses и Architecture Gate.
- **NOT SAFE:** удалять Python CI dependencies, пока соответствующие Rust/C tests не покрывают те же сценарии.
