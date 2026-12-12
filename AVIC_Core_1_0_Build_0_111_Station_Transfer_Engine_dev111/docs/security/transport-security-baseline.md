# AVIC Transport Security Baseline — Niagara 5 comparison

Status: engineering baseline proposal; implementation and test evidence are tracked separately.

## Reference boundary

Niagara 5's public feature timeline identifies signed modules/program code and remote access through Workbench. Tridium's Niagara Remote material documents HTTPS/WebSockets on TCP 443, MFA for remote station access, station-level RBAC, and TLS 1.2 or higher. Detailed WebService controls such as `Https Only`, certificate selection, and TLS minimum are documented in the available Niagara 4 Hardening Guide; those settings are a useful comparison, not proof of Niagara 5's exact UI or defaults.

AVIC adopts the security outcomes below without claiming undocumented implementation parity.

## Required AVIC behavior

1. **HTTPS-only browser access.** Workbench, REST/API calls, login/session exchange, and WebSocket traffic use HTTPS/WSS. TLS 1.2 is the minimum; TLS 1.3 is preferred. SSL, TLS 1.0, and TLS 1.1 are rejected. Production must not offer a silent HTTP fallback.
2. **PC and controller parity.** A PC-hosted Station and a controller-hosted Station expose the same HTTPS security contract. Each host has its own certificate identity; private keys are never copied between installations or devices.
3. **Certificate lifecycle.** Provide certificate inventory, CSR generation/import, certificate-chain validation, SAN/hostname validation, expiry health, renewal, replacement, and revocation workflows. Protect private keys with OS-backed secret storage where available; otherwise use encrypted storage with strict filesystem permissions. Never log private keys or export passwords.
4. **Trust validation.** Production certificates must chain to a configured trusted CA and match the requested hostname. A self-signed development certificate may be used only with an explicit trust/pinning action and a visible warning; never silently accept an unknown certificate.
5. **WebSocket protection.** WebSocket upgrades use WSS, validate Origin against an explicit allow-list, require the same authenticated session and authorization as the corresponding API, and reject token-in-query-string patterns.
6. **Proxy boundary.** A TLS reverse proxy is an allowed deployment topology, not an excuse to trust arbitrary forwarding headers. The proxy must strip client-supplied forwarding headers and set its own; AVIC accepts forwarded scheme/host only from an explicitly trusted proxy address. The backend listener remains loopback/private and is not directly exposed.
7. **Browser defenses.** Set HSTS on HTTPS production origins. Use Secure, HttpOnly, and SameSite session cookies when cookie-based browser sessions are introduced. Keep CSRF and Origin validation for state-changing requests. Apply a restrictive Content-Security-Policy and no-store to authenticated responses.
8. **Separate protocol security.** HTTPS protects the engineering/browser channel; it does not encrypt BACnet/IP, Modbus TCP, serial traffic, or arbitrary worker links. Where a protocol provides a secure variant (for example BACnet/SC), manage its certificates and trust independently. Internal AVIC service channels require their own authenticated transport/fencing design.
9. **Audit and failure behavior.** Record certificate changes, trust decisions, authentication events, and security configuration changes. Expired, revoked, hostname-mismatched, untrusted, or malformed certificates fail closed.

## Deployment profiles

- **Local engineering:** loopback listener may be used for local-only development. Production credentials must not be sent over a non-TLS network.
- **PC/Supervisor:** HTTPS terminates either in the Rust Host or in a managed TLS reverse proxy. The selected topology, trust boundary, certificate owner, and backend protection must be explicit.
- **Controller/JACE-like Station:** the Station itself must be capable of presenting its own HTTPS identity; remote access must not depend on an unsecured browser-to-controller hop.

## Current implementation evidence and gaps

- Engineering Host currently binds only to loopback and calls plain `axum::serve`; its module comments delegate remote TLS to a separately configured reverse proxy. This is not native HTTPS termination in AVIC.
- No certificate manager, TLS listener configuration, trusted-proxy allow-list, WSS endpoint, or HTTPS-only production gate has been verified in the inspected Host code.
- The Rust bearer-session authenticator is identity validation only and currently does not provide a browser login/cookie lifecycle or object-scoped authorization.
- Therefore HTTPS/certificate readiness is **0% implemented in the inspected Host path** until TLS termination and negative/positive transport tests exist. This is a conservative evidence score, not a claim that external deployment infrastructure is absent.

## Acceptance tests required before production

- Plain HTTP from a non-loopback interface is unreachable; production edge redirects or rejects HTTP without accepting credentials over it.
- TLS 1.0/1.1 and SSL handshakes fail; TLS 1.2 succeeds; TLS 1.3 succeeds where supported.
- Valid CA chain + matching SAN succeeds; unknown CA, expired, revoked, and hostname-mismatch certificates fail.
- Certificate renewal/replacement does not expose private keys and is auditable.
- WSS works only over HTTPS; invalid Origin and unauthenticated upgrade fail.
- Spoofed `Forwarded` / `X-Forwarded-Proto` from untrusted clients cannot mark a plaintext request secure.
- HSTS, CSP, no-store, Secure/HttpOnly/SameSite cookie flags, and CSRF behavior are verified at the deployed edge and host.
- Linux and Windows CI run format, tests, and clippy; hardware/controller tests verify the same station contract.
