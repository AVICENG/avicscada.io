# AVIC Core — current engineering direction

The active platform direction is **Rust Engineering Core + Rust Supervisor + Rust Station Runtime + C protocol workers + HTML/CSS/JavaScript Engineering Workbench**.

The former DEV-generation implementation and its installation instructions are historical records, not the current runtime or build procedure.

## Current repository facts

- The current main tree contains no Python source, bytecode, wheel packages, or Python package manifests.
- The previous generated build/lib copies and Python wheel checksum records have been removed.
- The existing Rust security source is an initial isolated security slice. It is not yet a complete Engineering Core.
- The existing HTML Workbench is a legacy UI starting point, not yet the new Niagara-aligned Workbench.
- The platform is not declared production-ready.

## Architecture documents

- docs/ARCHITECTURE_RU.md — target platform boundaries and ownership.
- docs/BUILD_NEXT_RU.md — implementation priorities and acceptance requirements.
- docs/ENGINEERING_WORKBENCH_RU.md — Workbench migration requirements.
- docs/STATION_TRANSFER_DEV111_RU.md — target Station Transfer semantics.
- docs/DEPLOYMENT_MANAGER_DEV110_RU.md — target deployment semantics.

## Build status

The Rust workspace and cross-platform build gates are being established. Until CI passes on Windows and Linux, the Rust security slice is not considered accepted. No legacy installation script should be used to start the active platform.
