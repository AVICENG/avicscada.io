# AVIC Core — current engineering direction

The active platform direction is **Rust Engineering Core + Rust Supervisor + Rust Station Runtime + C protocol workers + HTML/CSS/JavaScript Engineering Workbench**.

Historical DEV-generation builds are not the current runtime or build procedure.

## Current repository facts

- Rust Security Core is an initial isolated security slice, not yet a complete Engineering Core.
- The HTML Workbench is a starting point for the Niagara-aligned interface, not a completed Workbench.
- The repository contains initial C worker contract/test slices; protocol-driver completeness and end-to-end integration must be verified separately.
- The platform is not declared production-ready.

## Architecture documents

- docs/ARCHITECTURE_RU.md — target platform boundaries and ownership.
- docs/BUILD_NEXT_RU.md — implementation priorities and acceptance requirements.
- docs/ENGINEERING_WORKBENCH_RU.md — Workbench migration requirements.
- docs/STATION_TRANSFER_DEV111_RU.md — target Station Transfer semantics.
- docs/DEPLOYMENT_MANAGER_DEV110_RU.md — target deployment semantics.

## Build status

The Rust workspace and cross-platform build gates are being established. Until CI passes on Windows and Linux, the Rust security slice is not considered accepted. No historical installation script should be used to start the active platform.
