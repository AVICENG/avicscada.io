# DEV427 — MS/TP FSM correctness tail closure

Дата: 2026-12-02. PR #124 remains Draft.

- Reply-To-Poll accepted only from the current poll_station; foreign response cannot become next_station.
- Token-pass failure skips the local station when NS+1 wraps onto TS; next probe is TS+1.
- Queued TX metadata now carries queued_frame_type to output, alongside destination.
- Strict queued-frame validation rejects control frames, unknown type, invalid destination, inconsistent broadcast flags, and broadcast requests expecting replies. Broadcast TX is limited to Data-Not-Expecting-Reply.
- Regression tests cover foreign PFM source, TS wrap, and queued TX metadata.

Scope: pure-C deterministic FSM only. No UART/RS-485 HAL, Rust Serial Lease, Supervisor runtime lifecycle, or Station Runtime Data Plane was added. Worker main remains fail-closed.

Tests: regression source added; exact-head Linux/Windows CTest, ASan/UBSan, and physical RS-485 acceptance remain unverified. No pass is claimed.
