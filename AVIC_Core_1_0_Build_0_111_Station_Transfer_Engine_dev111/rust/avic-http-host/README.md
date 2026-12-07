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

## Slice 2 — fail-closed browser API security boundary

The Host now has a protected `/api/v1/*` route boundary:

- Session identity is resolved only through an injected `SessionVerifier`; the browser cannot submit user IDs or permissions as trusted claims.
- The default Host router installs `DenyAllSessions`, so no API session is accepted until a production verifier is wired.
- Session cookie parsing rejects missing, duplicate, malformed and non URL-safe opaque tokens.
- Read and write permissions are checked separately (`api:read` / `api:write`).
- Mutating requests require an exact same-origin Origin/Host match and a session-bound `X-Avic-CSRF` token, compared in constant time.
- Protected API routes still return `501 engineering_api_not_migrated` after passing the security gate. No project, point, command or driver operation is exposed.

This is a security boundary and an injectable contract, **not** a complete login system. Credential verification, durable session storage, session expiry/revocation, cookie issuance with HttpOnly/SameSite/Secure policy, user administration, role-to-permission mapping and audit persistence remain unimplemented. Until these are wired, the default router denies all sessions and the Host remains loopback-only.

- Added a scoped RBAC primitive matching the existing AVIC security model: permission IDs and installation/project/station grants are independent; wildcard permission does not grant wildcard resource scope. The trusted session verifier must populate these fields from server-side role templates and explicit grants.
- MFA assurance is carried as a principal attribute for future step-up policies; no login/MFA issuance is claimed in this slice.
