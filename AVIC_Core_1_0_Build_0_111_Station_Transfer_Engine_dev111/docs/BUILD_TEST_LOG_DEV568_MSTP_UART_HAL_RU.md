# DEV568 — BACnet MS/TP inherited-handle UART HAL

## Scope

Implemented the first C-side UART/serial HAL layer for Linux and Windows. The HAL attaches only to the serial descriptor/handle inherited from the Rust WorkerSupervisor; it does not open a serial device path and does not create a second port-ownership mechanism.

## Implemented

- `src/mstp_uart_hal.h`: platform-neutral API, status vocabulary, inherited-handle attach, 8N1 configuration, deadline-bounded read/write, bounded output-queue drain and close.
- `src/mstp_uart_hal_linux.c`:
  - Requires `AVIC_WORKER_SERIAL_FD=198`, `fd >= 3`, `isatty()`, successful `tcgetattr()` and `O_NONBLOCK`.
  - Restores `FD_CLOEXEC` on the child's inherited descriptor after validation.
  - Uses `CLOCK_MONOTONIC` absolute deadlines with `poll()` and partial `read()/write()` handling.
  - Maps hangup/error and serial-device removal errors (`EIO`, `ENXIO`, `ENODEV`, `ENOENT`, `EPIPE`) to `MSTP_UART_DISCONNECTED`.
  - Configures raw 8N1 and disables hardware flow control when `CRTSCTS` is available.
  - Implements bounded output-queue drain using `TIOCOUTQ`; it does not call unbounded `tcdrain()`.
- `src/mstp_uart_hal_windows.c`:
  - Parses `AVIC_WORKER_SERIAL_HANDLE` and validates `FILE_TYPE_CHAR` plus `GetCommState()`.
  - Configures synchronous 8N1 serial I/O and disables CTS/DSR and software flow control.
  - Recomputes remaining absolute deadline before each synchronous read/write and updates `COMMTIMEOUTS`.
  - Maps the specified device-removal/aborted I/O errors to `MSTP_UART_DISCONNECTED`.
  - Implements bounded output-queue drain through `ClearCommError()` / `COMSTAT.cbOutQue`.
- CMake selects the platform backend, links the HAL into the worker target, and registers `avic_bacnet_mstp_uart_hal_tests` with CTest.
- The initial negative test rejects a non-TTY pipe descriptor on Linux and a regular file handle on Windows.
- Worker startup remains fail-closed. The diagnostic distinguishes the implemented inherited-handle HAL from the still-incomplete MS/TP runtime integration and admission path.
- CI compile blocker fixed: removed the unused local `poll_bridge` declaration from `tests/test_mstp_rx_fsm_bridge.c`. It was not referenced by the test and triggered GCC `-Werror=unused-variable` and MSVC C4101/C2220.

## Architecture constraints preserved

- Rust Supervisor remains the sole owner of the Serial Lease and process lifecycle.
- Linux descriptor remains the Supervisor-assigned FD 198; the child restores close-on-exec after attach.
- Windows uses the inherited handle already restricted by Rust's explicit process handle list.
- C HAL does not accept or open a device path.
- DE/RE direction control and physical RS-485 turnaround are explicitly out of scope for this stage.

## Validation status

### CI for code commit `c98ffe8024701431e660ce043307a10e83041aa1`

- **BACnet MS/TP C Worker CI — ubuntu-latest: PASS.**
  - CMake Configure: PASS.
  - Build: PASS.
  - CTest: **10/10 passed**, including `avic_bacnet_mstp_uart_hal_tests`.
- **BACnet MS/TP C Worker CI — windows-2025: PASS.**
  - CMake Configure: PASS.
  - Build: PASS.
  - CTest: **10/10 passed**, including `avic_bacnet_mstp_uart_hal_tests`.
- **Architecture Gate: PASS** (run #1835; mandatory architecture review and PR sections accepted).
- Exact CI runs: MS/TP run #626 (`47114730882`), Architecture Gate run #1835 (`47114816920`).
- The documentation update that records these results is a follow-up commit; its own exact-HEAD CI must be checked separately.

### Not yet validated / remaining limitations

- No local Linux/Windows build is claimed; the confirmed build/test results above are from GitHub Actions.
- Sanitizer execution is not claimed.
- PTY/socat loopback, com0com virtual COM, USB-UART unplug fault injection, physical DE/RE timing, and hardware acceptance remain pending.
- Output-queue drain is not a physical-wire-empty guarantee; the later direction-control stage must provide and validate actual RS-485 transmit turnaround timing.
- The HAL is not yet activated by the Worker runtime; runtime lifecycle/admission and Station Runtime data-plane integration remain out of scope.

## Acceptance

Status: **IMPLEMENTED — CI TESTED ON LINUX/WINDOWS — NOT HARDWARE ACCEPTED**.

No operational MS/TP Worker or physical RS-485 readiness is claimed. The two-platform CTest result validates the current compile and negative-handle test suite only; it does not replace PTY/COM loopback, unplug fault injection, DE/RE timing validation, or hardware acceptance.
