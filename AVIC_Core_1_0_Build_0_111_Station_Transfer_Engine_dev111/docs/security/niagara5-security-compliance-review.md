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
| Identity database encryption | No public N5 evidence found that establishes exact at-rest database format or cipher | `open_encrypted()` uses versioned AES-256-GCM SecretStore envelopes, installation-bound AAD, and rejects plaintext in production; tests cover encrypted reopen, tampering, context mismatch, and explicit migration. Platform key durability and Windows file ACLs remain incomplete. | Implemented primitive + store integration; platform acceptance pending |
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
5. Preserve the implemented versioned AES-256-GCM IdentityStore envelope and
   stable associated-data context. Missing/wrong key, tampering, and unknown
   format must fail closed; an existing unreadable database must never be
   replaced by an empty database. Keep plaintext migration explicit,
   transactional, backed up, reopened, authenticated and verified before
   replacement. Complete durable platform key lifecycle and filesystem ACLs.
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

## Windows IdentityStore fail-closed change

At commit `a5d435942ab56a59b198c43dfba226abe6faabc2`, the production non-Unix
permission verifier no longer returns success without checking a security
descriptor. It now rejects IdentityStore access until native Windows
handle-based owner/SID and DACL verification is implemented. The limited
regular-file check is compiled only for test binaries and is not acceptance
evidence. This is a fail-closed availability gate, not completed DACL
enforcement. Windows production IdentityStore remains unavailable; directory
durability, restrictive ACL creation, reparse-point protection, and negative
Windows DACL tests remain open.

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


## Additional Niagara 5 UI, compatibility and lifecycle evidence

Tridium's Niagara 5 FAQ (updated October 27, 2025) adds important product
constraints:

- Niagara 5 keeps both Workbench (bajaui) and HTML (bajaux) UI frameworks;
  it does not replace them with one new UI framework.
- N5 introduces a modernized navigation/layout and new themes, including
  light and dark modes.
- Standard Niagara Px graphics are intended to migrate from N4 to N5, although
  widget/label alignment can be affected by the UI refresh.
- N5 Supervisor is intended to communicate with mixed AX/N4/N5 stations and
  should be the highest version in a mixed system.
- N4 modules require refactoring for Java 25 compatibility, and every module
  must have a valid signature to load in N5.
- The FAQ's 2025 roadmap targeted GA in Q4 2026, while the current public N5
  product page still presents the phased 2026 rollout and beta stage. These
  public pages do not let this review independently confirm the final GA
  build/status; use current partner release notes and compatibility matrix
  before making version-specific compatibility claims.

FAQ source:
https://pages1.tridium.com/rs/808-SGM-271/images/N5-FAQ.pdf

### AVIC architecture implications

AVIC should not reduce Niagara's UI model to "HTML only". Keep the user's
chosen AVIC implementation stack (Rust core + HTML5/JavaScript UI + C protocol
workers), but preserve the product-level separation Niagara demonstrates:
engineering Workbench capabilities, browser-facing HTML views, and the
station runtime are distinct surfaces over one canonical station model.

For AVIC, that means:
- Rust owns the canonical engineering/runtime model and all authorization.
- HTML5/JavaScript Workbench is the primary AVIC engineering client; published
  operator pages are a separate constrained client surface.
- Both clients call the same Rust APIs and enforce the same resource-scoped
  permissions; no browser-owned authorization state.
- Controller and PC run the same station artifact contract; controller UI
  rendering may be resource-constrained but must not fork the engineering model.
- Every installable AVIC extension, driver package, FBD/program artifact and
  deployment bundle must be signed and verified before activation. Signing
  must include signer identity, trust policy, revocation and anti-rollback.
- Mixed-version migration needs an explicit compatibility matrix and staged
  migrator. Do not promise automatic import of arbitrary old project content.


## Windows DACL code-level finding (exact current source)

The current `identity_store.rs` still contains `#[cfg(not(unix))] fn verify_private_file_permissions(_metadata) -> Ok(())`. On Windows this branch accepts file metadata without inspecting the security descriptor. The Windows ACL design document is only a contract; it is not enforcement. In addition, `sync_directory` is currently a Windows no-op. Therefore Windows IdentityStore filesystem security and durability remain **NOT ACCEPTED**, even though the current Windows CI passes the existing test suite. Passing CI does not establish DACL correctness when the tests do not exercise the required ACL policy.

Required implementation before acceptance: handle-based owner/DACL inspection and restrictive ACL creation for the parent directory, database, lock, backup and temp file; reject null/absent DACL, broad principals, unsupported ACEs, owner mismatch and reparse substitution; provide real Windows durability semantics or explicitly document and test the supported guarantee. Add Windows tests under a non-elevated service identity, including negative ACL cases and migration/crash recovery. Keep Windows storage security readiness at 0% until these tests pass.
