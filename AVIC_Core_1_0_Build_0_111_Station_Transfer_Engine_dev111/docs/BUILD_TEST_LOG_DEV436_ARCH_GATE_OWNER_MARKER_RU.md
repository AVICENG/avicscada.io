# DEV436 — Architecture Gate owner-thread marker alignment (2026-12-02)

- DEV433 corrected runtime_src initialization order; the subsequent Architecture Gate run advanced to DEV410 checks.
- Gate then failed because it expected a nonexistent struct-field spelling `_generation_ledger: Option<HostGenerationLedger>`.
- Inspected the production dispatcher: the ledger is a local owner-thread value passed into `run_dispatcher`, whose actual ownership parameter is `mut generation_ledger: Option<HostGenerationLedger>`; the production bootstrap opens it before readiness and passes it into the dispatcher.
- Updated the marker to the actual mutable owner-thread parameter. This aligns static gate evidence with the implementation; it does not weaken the ledger ownership requirement or claim dynamic DriverInstance start/SerialLease integration.
- Exact-head Architecture Gate must rerun; no pass claimed.
