# BACnet branch reconciliation — canonical integration line

Date: 2026-12-23

Canonical branch: `work/bacnet-single-line-2026-12-20`
Reviewed head before this record: `1e55decde1d55cb37c1b9314e870e08c3e515413`
Pull request: #285

## Policy

All BACnet implementation changes land on the canonical branch above. Donor branches are read-only sources for comparison; they are not parallel development targets. Port only isolated behavior that is absent from the canonical tree and whose ownership does not create a second runtime, protocol stack, queue, or UI path. Do not merge a donor branch wholesale merely because Git reports it as diverged.

The Niagara ZIP remains the behavioral reference. Java classes are not copied. Product/runtime/UI/test/build paths remain Rust + HTML5/JavaScript + C; Python code and Python-only harnesses from historical branches are not candidates for integration.

## Branch comparison results

Compared donor refs against the canonical branch with GitHub compare:

- `work/bacnet-calendar-learn-current`: the Schedule/Calendar import implementation, Niagara property catalog, transactional Station mapping, C codec and HTML tree changes are already present in the canonical tree. No wholesale merge; the donor's implementation is superseded by the integrated versions.
- `work/bacnet-niagara-schedule-reference-inference`: same Schedule/Calendar family with overlapping Rust/API/tree/C changes. Treat as a historical donor, not a second implementation.
- `work/bacnet-schedule-calendar-import-current`: overlaps the same integrated Schedule/Calendar paths; do not merge over the canonical versions.
- `work/bacnet-schedule-import-worker` and `work/bacnet-schedule-niagara-wire-import`: contain a separate C Schedule wire decoder and related API/runtime changes. The canonical branch already contains `bacnet_schedule_wire.c/.h`; compare individual behavior before any future port. Do not replace the canonical files with an older donor snapshot.
- `work/bacnet-schedule-value-validation`: validation changes overlap the canonical Schedule plan/tests. No wholesale merge.
- `work/bacnet-niagara-mixed-name-gate-current` and `work/bacnet-niagara-mixed-name-gate-rebased`: Niagara parity documents and mixed-name discovery tests are already present in the canonical tree. No duplicate copy.
- `work/bacnet-niagara-mixed-name-gate` and `work/bacnet-rpm-object-name-test`: contain discovery simulator test changes only. They are narrow test donors; compare against current simulator E2E before porting.
- `work/bacnet-http-learn-e2e-dev`: API/E2E changes are already represented in the consolidated branch history; no branch merge.
- `work/bacnet-server-niagara-export-model`: contains broad server/COV/file/history/server-model work, but the canonical branch already has the corresponding modules and parity documentation. Do not merge its large divergent snapshot over current files.
- `work/bacnet-mstp-uart-hal-dev568`, `work/bacnet-mstp-mac-tx-cycle-dev429`, `work/bacnet-mstp-integrated-dev573`, and `ci/bacnet-mstp-c-worker-gate-dev435`: contain MS/TP UART HAL and/or a separate AVIC frame/MAC/FSM implementation. The canonical MS/TP Worker intentionally uses the pinned upstream BACnet Stack as the sole MS/TP MAC/frame/token/RX/TX authority and an inherited-handle serial HAL. Importing the donor FSM/MAC wholesale would create a second protocol implementation and violate that ownership rule. The UART HAL donor's CMake/main do not match the canonical upstream-stack adapter; no safe file-level cherry-pick was established in this review.
- `drivers/bacnet-network-discovery-dev300` and `drivers/bacnet-c-whois-discovery-dev294`: contain legacy `avic_core/*.py`, Python tests and Python smoke tools in addition to old C discovery changes. Those files are explicitly excluded. Current Rust/C discovery is the canonical implementation; only a demonstrably missing C behavior may be ported after exact source comparison.
- `drivers/bacnet-ip-c-worker-dev250`, `drivers/bacnet-ip-c-worker-dev277`, `drivers/bacnet-ip-c-worker-dev278`, `drivers/bacnet-c-worker-acceptance-dev283`, `drivers/bacnet-c-worker-adapter-dev281`, `drivers/bacnet-c-worker-ipc-hardening-dev284`, `drivers/bacnet-c-worker-ipc-recovery-dev284`, and `drivers/bacnet-c-worker-quality-dev282`: no commits ahead of the canonical branch in the compare result; no missing changes to port.
- `drivers/bacnet-ip-c-worker-dev279`: only small CMake/value-codec differences plus a build log; compare against current codec before any cherry-pick.
- `drivers/bacnet-ip-prep-dev250`: documentation-only preparation donor; not an implementation source.
- `fix/bacnet-cmake-escaped-newlines` and `fix/bacnet-windows-codec-hang-diagnostics`: narrow historical fixes. Do not import without proving the exact defect still exists in the canonical CMake/tests.
- `work/bacnet-ip-rust-runtime-dev442` and `work/bacnet-manager-contracts`: no commits ahead of canonical in compare results.

## Result

No donor branch was merged wholesale. No duplicate runtime, parallel BACnet MAC/FSM, legacy Python path, or stale discovery/UI implementation was added. This review records comparison and exclusion decisions; it does not claim that remote Git branch refs have been deleted. Branch deletion remains a separate repository-maintenance action and must not be reported as completed without an explicit successful delete operation.

## Verification boundary

GitHub compare establishes branch/file divergence only. It does not prove that a donor's tests pass or that its code is better. Every future port must include: exact source diff, canonical integration, ownership/sequence review, tests on the new canonical HEAD, and CI evidence. Empty or pending workflow results are not PASS.
