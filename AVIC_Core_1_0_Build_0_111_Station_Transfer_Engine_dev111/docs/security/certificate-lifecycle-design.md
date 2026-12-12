# AVIC Certificate Lifecycle — Niagara-aligned design

Status: design contract. This document does not claim that certificate lifecycle management is implemented.

## Reference and scope

Niagara public material describes TLS-secured station access, per-station certificate selection, and remote access using HTTPS/WebSockets with MFA and station-level role controls. The available detailed station-security material is from Niagara 4; it is used as a security-pattern reference, not represented as proof of Niagara 5's exact screens or defaults.

AVIC must provide the same security outcomes for PC-hosted and controller-hosted Stations. Every host has its own cryptographic identity. A Supervisor certificate must never be copied to a controller, and a controller certificate must never be reused on another controller.

## Ownership

- Rust Engineering Host owns HTTPS listener lifecycle and consumes an immutable, validated active TLS configuration.
- Rust Security Core owns certificate metadata, trust policy, lifecycle state, audit events, and authorization checks.
- OS-backed secret storage owns private-key protection where supported. A platform-specific adapter is required; private keys must not be stored in the ordinary engineering project tree.
- C protocol workers do not read, write, renew, or own HTTPS certificates.
- HTML/JavaScript Workbench may request authorized lifecycle operations, but never receives private-key bytes or private-key passwords.

## Certificate record

Each managed certificate record contains:
- stable certificate ID and owning installation / host / station ID;
- subject, issuer, serial number, SHA-256 fingerprint;
- Subject Alternative Names and allowed DNS/IP identities;
- not-before and not-after timestamps;
- key algorithm and strength metadata;
- trust source / CA identifier and chain-validation result;
- lifecycle state: Pending, Active, Expiring, Expired, Revoked, Rejected, or Replaced;
- private-key handle from the OS secret store (never the private-key material);
- creation, import, activation, renewal, replacement, and revocation audit references.

Do not persist private-key bytes, PEM private-key text, passwords, or bearer tokens in this record.

## Required workflows

1. **Generate CSR:** create the private key inside the host's protected key store; export only the CSR and public metadata. The private key must be non-exportable where the platform supports it.
2. **Import signed certificate:** parse the leaf and chain, verify key correspondence, validity period, allowed algorithms, key strength, CA chain, key usage / extended key usage, and SAN identity before accepting it.
3. **Trust:** trust anchors are explicitly configured. Unknown/self-signed certificates are rejected by default. A development trust exception requires an explicit administrator action, a visible warning, a narrow host identity, and an audit event.
4. **Activate:** validate the certificate again against the actual listener hostname/IP identity; stage the new TLS configuration; atomically switch new handshakes to it; preserve established connections only for their normal bounded lifetime.
5. **Renew / replace:** stage and validate the replacement before activation. Failed renewal leaves the currently valid certificate active and raises a health alarm; it must not silently downgrade to HTTP.
6. **Expiry monitoring:** expose remaining validity as health state and alarm before expiry using configurable warning windows. Clock uncertainty must be visible and must not be used to extend certificate validity.
7. **Revoke:** mark the certificate revoked, reject it for new handshakes/trust decisions, remove it from active selection, and audit actor, reason, and time. Revocation status must be checked according to the configured trust policy.
8. **Delete:** remove certificate metadata only after deactivation and key-destruction confirmation; retain security audit history.

## Fail-closed invariants

- No plaintext fallback from an HTTPS-only production listener.
- No certificate activation if chain, hostname/SAN, validity, key match, key usage, or trust validation fails.
- No private-key bytes in API responses, logs, audit details, project exports, backups, or browser storage.
- No shared private key across distinct PC/controller Station identities.
- No unauthenticated certificate-management route; every mutation requires an authorized security-administrator role and step-up authentication.
- Certificate and trust changes are append-only audited; audit failure blocks the mutation.
- A failed certificate reload never disables TLS or enables HTTP.
- Browser-facing WebSocket connections use WSS and the same identity, session, Origin, and authorization policy as HTTPS API requests.

## Rust service boundary

The future Rust API should expose typed operations, not filesystem paths:
- `create_csr(owner, subject_alt_names, key_policy)`
- `inspect_certificate(certificate_id)`
- `stage_certificate(owner, certificate_chain, key_handle)`
- `activate_certificate(certificate_id)`
- `renew_certificate(certificate_id, renewal_source)`
- `revoke_certificate(certificate_id, reason)`
- `certificate_health(owner)`

The caller must not choose arbitrary key-file paths. File import is bounded, size-limited, parsed as untrusted input, and staged outside the active configuration. Every operation resolves the caller's Installation/Project/Station scope in Rust; browser-supplied role IDs are never authoritative.

## Acceptance tests before production

- CSR key generation stores private material only in the protected key store; exported CSR contains no private key.
- Correctly signed, matching SAN certificate activates; mismatched key, SAN, issuer, expired, not-yet-valid, revoked, weak-key, and invalid-usage certificates are rejected.
- Renewal swaps the TLS configuration for new handshakes without dropping healthy existing connections.
- Failed renewal leaves the previous valid certificate active and HTTPS-only remains enforced.
- Expiry warning and expired states are deterministic under an injected clock.
- Revoked certificates cannot be reactivated without an explicit new trust decision.
- Two Station identities cannot activate the same private-key handle.
- Unauthorized users cannot inspect or mutate certificate state; station A administrators cannot manage station B certificates.
- Audit-store failure blocks certificate mutation.
- Private-key material never appears in logs, audit output, API responses, or exported engineering artifacts.
- Linux and Windows CI cover format, tests, clippy, and platform secret-store adapters; controller hardware tests verify the same Station contract.

## Implemented Rust domain slice

The Security Core now contains a certificate metadata model with:
- installation / host / optional Station ownership;
- validated public metadata fields, SHA-256 fingerprint shape, SAN bounds, and validity-window checks;
- an opaque protected-key handle (not a filesystem path or key bytes);
- deterministic Active / Expiring / Expired time-state refresh;
- terminal Revoked and Replaced lifecycle handling;
- unit tests for metadata bounds and lifecycle transitions.

This is domain-model code only. It does not parse X.509, verify CA chains or SAN identity cryptographically, generate CSRs, access an OS key store, persist an inventory, or reload TLS configuration. Those capabilities remain unimplemented and must not be inferred from this model.

## Current implementation gap

The current Engineering Host HTTPS path loads a PEM chain and key at startup. It has no certificate inventory, CSR generator, trust-store policy, expiry monitor, renewal/revocation workflow, protected-key adapter, or runtime TLS reload service. Those capabilities remain unimplemented until code and tests demonstrate them.
