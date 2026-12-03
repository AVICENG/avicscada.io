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
- The initial test rejects a non-TTY pipe descriptor on Linux and a regular file handle on Windows.
- Worker startup remains fail-closed. The diagnostic now accurately distinguishes the implemented inherited-handle HAL from the still-incomplete MS/TP runtime integration and admission path.

## Architecture constraints preserved

- Rust Supervisor remains the sole owner of the Serial Lease and process lifecycle.
- Linux descriptor remains the Supervisor-assigned FD 198; the child restores close-on-exec after attach.
- Windows uses the inherited handle already restricted by Rust's explicit process handle list.
- C HAL does not accept or open a device path.
- DE/RE direction control and physical RS-485 turnaround are explicitly out of scope for this stage.

## Validation status

- Source and CMake/CTest target added.
- **Not yet built or executed locally in this change.**
- Linux/Windows CI and sanitizer results are pending.
- PTY/socat loopback, com0com virtual COM, USB-UART unplug fault injection, physical DE/RE timing, and hardware acceptance remain pending.
- Output-queue drain is not a physical-wire-empty guarantee; the later direction-control stage must provide and validate actual RS-485 transmit turnaround timing.

## Acceptance

Status: **IMPLEMENTED — NOT TESTED / NOT ACCEPTED**. No operational MS/TP Worker or hardware readiness is claimed.
