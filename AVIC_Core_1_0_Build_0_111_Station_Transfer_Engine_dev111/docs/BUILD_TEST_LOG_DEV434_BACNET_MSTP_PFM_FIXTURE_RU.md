# DEV434 — BACnet MS/TP PFM reply fixture alignment (2026-12-02)

- Exact-head Linux CI for DEV432/433 compiled all MS/TP targets and passed config, frame codec, RX parser, MAC, worker-version and fail-closed tests.
- The remaining FSM failure was isolated to `pfm_reply_pass_token_metadata`: fixture left `poll_station` inherited from earlier state transitions, while the received Reply-To-Poll source was hard-coded to 6. The production FSM correctly requires Reply-To-Poll source == current poll_station and rejects foreign replies.
- Fixture now explicitly sets `poll_station=6`, `next_station=5`, `sole_master=false`; accepted source 6 is then the discovered next master and expected token destination is 6.
- Existing `foreign_pfm_reply_drops_token` remains a separate negative regression.
- This is a test-fixture correction only; no relaxation of the FSM validation and no claim of operational MS/TP.
- Exact-head Linux/Windows CI must rerun; RS-485 HAL, Rust SerialLease, Supervisor lifecycle, Data Plane and hardware acceptance remain open.
