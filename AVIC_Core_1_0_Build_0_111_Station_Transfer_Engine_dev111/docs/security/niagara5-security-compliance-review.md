# Niagara 5 security comparison — AVIC PR #257

Review date: 2026-12-12
Scope: HTTPS transport, certificate lifecycle, identity storage, authentication,
authorization, audit, signed software, remote engineering and security posture.

## Reference discipline

This review separates three evidence classes:

1. **Niagara 5 public product statements** — Tridium's Niagara Features Timeline
   and Niagara 5 product page. Tridium lists a Java 25 platform foundation,
   mandatory software module and program-code signing, remote Niagara access
   directly through Workbench, remote software management, and a new Supervisor
   installation experience.
2. **Niagara Remote service statements** — Tridium's current Niagara Remote
   product materials describe HTTPS/WebSockets on port 443, TLS 1.2 or higher
   (TLS 1.3 recommended), MFA for remote access, station-level fine-grained
   RBAC, outbound station WebSocket connectivity, and station login after
   portal authentication. These are documented Remote service controls; do not
   assume every local Niagara 5 listener or internal service has identical
   implementation/defaults.
3. **Niagara 4 documentation** — detailed Station Security Guide, Platform
   Guide, and Hardening Guide material about certificate management views,
   protocol selectors, UserService/RoleService, security dashboard details,
   audit-log handling, and HTTPS-only settings is Niagara 4 material. It may
   inform AVIC threat modelling, but it is not evidence of exact Niagara 5 UI,
   configuration defaults, or implementation.

Public sources:
- Niagara 5 feature timeline:
  https://www.tridium.com/us/en/Learn/about-us/niagara-timeline
- Niagara 5 product / release information:
  https://www.tridium.com/us/en/Products/niagara/niagara5
- Niagara Remote security and connection model:
  https://www.tridium.com/us/en/Products/niagara-cloud-suite/niagara-remote
- Niagara Cyber Defense (general Niagara Framework capabilities; do not
  attribute every detail to Niagara 5 without N5-specific confirmation):
  https://www.tridium.com/us/en/Products/niagara-cyber-defense

The public Niagara 5 product page continues to describe a 2026 phased rollout
and does not itself establish a generally available final release or publish
a complete N5 security configuration manual. Re-check Tridium's current
partner documentation before asserting any unlisted N5 default.

## Functional comparison

| Area | Niagara 5 evidence | AVIC implementation evidence in PR #257 | Readiness |
|---|---|---|---:|
| HTTPS-only engineering listener | Niagara Remote documents HTTPS/WSS on 443; do not infer all local listener defaults | Rust Host has explicit HttpsOnly policy, blocks plaintext serve path, provides TLS serve path and HSTS middleware; unit tests cover policy/header, but positive/negative real TLS handshake and browser integration are not yet evidenced | 45% |
| TLS protocol/cipher policy | Niagara Remote documents TLS 1.2+ and recommends TLS 1.3 | AVIC currently relies on rustls/axum-server defaults; no verified AVIC integration tests proving negotiated TLS 1.2/1.3 policy, cipher policy, or rejection of legacy versions | 20% |
| Certificate lifecycle | Niagara Cyber Defense describes certificate status visibility across stations; detailed certificate workflows in available guides are N4 unless separately confirmed | AVIC has certificate metadata, owner identity, SAN bounds, fingerprint shape, validity states and opaque key handle; no X.509 parsing/chain/SAN cryptographic validation, CSR, CA workflow, persistent inventory, revocation checking, or atomic live reload | 15% |
| Private-key protection | N5-specific public details are insufficient to claim a particular local key-store implementation | AES-256-GCM SecretStore primitive exists; Linux kernel keyring adapter is volatile; TPM2 durable unsealing not implemented; Windows DPAPI primitive exists but DACL/persistent provider not implemented | 20% |
| Identity database encryption | No public N5 evidence found that establishes exact at-rest database format or cipher | IdentityStore still reads/writes plaintext JSON; AES-GCM is not integrated. Encrypted IdentityStore persistence readiness is 0% | 0% |
| MFA for remote access | Niagara Remote explicitly requires MFA before remote session; station credentials are also required | No complete MFA enrollment/challenge/recovery/step-up flow evidenced in this PR | 0% |
| Station-level RBAC | Niagara Remote documents fine-grained station-level role access | AVIC has scoped role-assignment primitives in adjacent security work; end-to-end HTTPS route authorization and tested Station/Project/Installation enforcement are not proven by this PR | 20% |
| Security audit / posture dashboard | Niagara Cyber Defense documents security audit history and a dashboard covering non-secure services, certificates and module signatures; this is general Niagara Framework evidence, not all N5-new | AVIC Engineering Host has an audit chain initialized and verified at startup; no complete equivalent security posture dashboard or all security event coverage evidenced | 20% |
| Mandatory module/program signing | Explicit Niagara 5 feature | AVIC equivalent signing, trust-root management and load-time verification are not evidenced in PR #257 | 0% |
| Remote Workbench engineering | Explicit Niagara 5 feature | AVIC remote Workbench session architecture and secure remote engineering are not evidenced in PR #257 | 0% |
| Remote software management | Explicit Niagara 5 feature | AVIC signed update/package management, staged deployment, rollback and remote fleet management are not evidenced in PR #257 | 0% |

Readiness percentages above are conservative evidence estimates for the specific
capability slice, not Niagara parity scores and not product-wide completion.
They must be revised only from code and passing tests on the current PR HEAD.
A primitive or design document alone does not count as an implemented workflow.

## Required AVIC decisions from the comparison

1. Keep HTTPS-only as a production invariant. HTTP may exist only as an explicit
   loopback development path; no non-loopback plaintext listener.
2. Enforce TLS 1.2 minimum and TLS 1.3 where supported; add integration tests
   for successful handshakes, legacy-version rejection, invalid certificate,
   hostname/SAN mismatch, and untrusted chain.
3. Implement per-installation/per-host/per-station certificate identity.
   Private keys never enter the browser, engineering tree, project export,
   ordinary logs, or plaintext database.
4. Complete durable Linux TPM2/systemd credential integration and Windows
   DPAPI plus restrictive DACL enforcement before claiming protected key
   persistence. The Linux kernel keyring is a volatile runtime keyring, not
   the durable root of trust.
5. Encrypt IdentityStore at rest using versioned AES-256-GCM envelopes and
   stable associated-data context. Missing/wrong key, tampering, and unknown
   format must fail closed; an existing unreadable database must never be
   replaced by an empty database. Plaintext migration must be explicit,
   transactional, backed up, reopened, authenticated and verified before
   replacement.
6. Add MFA/step-up authentication for remote engineering and sensitive
   certificate/license/role operations. Keep station-local authentication
   distinct from cloud/portal authentication.
7. Resolve role grants against the resource scope on every route. A Station
   grant must not become Project- or Installation-wide authority.
8. Provide a security posture view for insecure listeners, certificate
   expiry/trust/revocation, unsigned artifacts, weak authentication settings,
   disabled users, and audit pipeline health.
9. Require signed AVIC modules, program artifacts, updates and deployment
   bundles, with trust-root management, signature verification before load,
   rollback protection and auditable signer identity.
10. Remote Workbench and remote software management must use an outbound
    authenticated connection model where practical, MFA, scoped RBAC, session
    revocation, and complete audit. Do not open unsolicited inbound controller
    ports solely to enable remote engineering.

## Current PR #257 conclusion

PR #257 is a useful initial HTTPS/security foundation, not a Niagara 5 security
equivalent. Its implemented slice is transport policy + TLS listener +
HSTS tests, certificate metadata, AES-GCM primitive, and early platform key
protection adapters. The highest-risk gaps remain encrypted IdentityStore
persistence, durable platform key protection, certificate cryptographic
validation/lifecycle, MFA, route-level scoped authorization, signed software,
and security posture visibility.

Keep this PR draft until current-HEAD Linux and Windows CI, real TLS
integration tests, and security migration tests pass. Do not merge based on
architecture documents or unit tests of isolated primitives alone.
