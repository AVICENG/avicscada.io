# DEV437 — Architecture Gate contract wording and Modbus Windows runtime path (2026-12-02)

- Architecture Gate failed on exact HEAD because DEV403 document lacked the exact safety marker `does not create a dynamic WorkerSpec`. Added the statement to the normative status section: current descriptor parser/profile registry does not create dynamic WorkerSpec; only future Host-owned profile binding + dynamic registration may do so. No runtime capability is claimed or gate weakened.
- Modbus Windows exact-head CI built both binaries but worker processes exited with 0xC0000135 (STATUS_DLL_NOT_FOUND). Workflow ran pytest in a PowerShell environment that did not inherit the MSYS2 UCRT64 runtime bin directory used by the build shell.
- Windows export step now adds `C:\msys64\ucrt64\bin` to subsequent job PATH so the compiled workers can resolve their UCRT64/libmodbus/Jansson runtime dependencies during IPC tests.
- Added an objdump import inspection step for both dedicated binaries so the CI log records exact imported DLL names. This is diagnostic and a CI runtime-path correction; it does not yet claim a self-contained distributable package.
- Linux Modbus suite was green on the recorded run. Windows must rerun on this exact HEAD; no pass claimed.
- PR #124 remains Draft; production packaging still needs an explicit runtime-dependency bundle/installer acceptance rather than relying on a developer PATH.
