# AVIC Rust HTTP Host — migration slice 1

This crate begins the Python retirement path without changing or deleting the
existing Workbench implementation.

## Included now

- Rust HTTP process using Axum/Tokio.
- Same-origin serving of the existing HTML/CSS/JavaScript asset directory.
- Read-only `GET /api/v1/health` endpoint.
- Explicit loopback-only bind guard (`127.0.0.1:8080` by default).
- Basic response hardening headers.
- Graceful shutdown on Ctrl+C.
- Unit tests for loopback enforcement, health response and static HTML serving.

## Explicitly not implemented

- Authenticated user sessions, RBAC, CSRF and write audit.
- Engineering domain API or Rust Project/Station Store integration.
- Driver/Supervisor/Station Runtime control endpoints.
- Production network exposure, TLS termination or installer integration.
- Full Workbench parity.

The health response reports `engineering_api: not-yet-migrated`; this is
intentional. The crate does not proxy requests to Python and does not start a
Python process. The current FastAPI Workbench remains temporarily available
until equivalent Rust services and UI workflows are implemented and verified.
Do not remove FastAPI/Uvicorn or Python packages as part of this slice.

## Run locally

From this directory:

```powershell
cargo test
cargo run
```

Optional environment variables:

- `AVIC_WORKBENCH_BIND`: loopback socket address only.
- `AVIC_WORKBENCH_STATIC_DIR`: path to the existing `avic_core/ui/static`
  directory. If omitted, the repository-relative asset directory is used.

This is an initial development host, not a production security acceptance.
