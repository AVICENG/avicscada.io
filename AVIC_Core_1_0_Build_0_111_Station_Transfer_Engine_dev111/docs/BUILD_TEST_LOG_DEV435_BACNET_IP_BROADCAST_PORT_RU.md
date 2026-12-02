# DEV435 — BACnet/IP explicit local and broadcast UDP ports (2026-12-02)

- Exact-head BACnet/IP Linux simulator CI built successfully but Who-Is/I-Am returned zero devices while the pinned bacserv was configured on UDP/47808.
- Worker previously set only BACNET_IP_PORT (its local receive port) before dlenv_init; broadcast destination port was left to the upstream stack default. That made the configured remote BACnet/IP port ineffective for discovery.
- start_stack now explicitly sets BACNET_IP_BROADCAST_PORT from the validated configured remote port (w->port), while BACNET_IP_PORT remains the worker's local receive port (w->local_port). Both Windows and POSIX environment setup fail closed if either assignment fails.
- This preserves separate local/remote ports and does not change host process ownership or data-plane routing.
- Exact-head Linux/Windows build and simulator Who-Is/I-Am acceptance must rerun. No BACnet/IP readiness or hardware acceptance is claimed.
