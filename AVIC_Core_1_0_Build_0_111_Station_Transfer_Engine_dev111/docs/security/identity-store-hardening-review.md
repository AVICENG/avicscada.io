# AVIC Identity Store — Security Hardening Review

Status: encrypted IdentityStore persistence and explicit plaintext migration are implemented in Rust source. Linux kernel-keyring and systemd credential ingestion primitives exist. Windows DACL enforcement and durable platform key provisioning are still release blockers; latest CI must pass before any readiness increase.

## Verified protections in the current Rust source

File reviewed: `rust/avic-security-core/src/identity_store.rs`.

- Passwords are stored as Argon2id PHC password hashes, not plaintext passwords.
- Session bearer tokens are returned only at issuance; the database stores SHA-256 token digests.
- On Unix, the lock file and atomic temporary database file are created with mode `0600`.
- On Unix, loading the database rejects permissions that grant group or other users any access.
- Writes use a temporary file, `sync_all`, atomic replacement, and directory sync on Unix.
- Database size and record counts have explicit bounds.

## Gaps that remain

1. **Windows ACL enforcement is absent in this code path.** The `#[cfg(not(unix))]` fallback for `verify_private_file_permissions` returns success without checking the Windows DACL. The Windows temporary file is created without an explicit restricted security descriptor in this module. Do not treat Windows identity-store confidentiality as verified.
2. **Windows ACL enforcement remains absent in this code path.** The `#[cfg(not(unix))]` fallback for `verify_private_file_permissions` still returns success without checking the Windows DACL. Windows temporary files and parent directories do not yet receive a restricted explicit security descriptor. Do not treat Windows identity-store confidentiality as verified.
3. **Durable platform key provisioning is incomplete.** Linux kernel keyrings are volatile; TPM2-backed systemd credential provisioning and reboot/recovery are not yet integration-tested. Windows DPAPI wrapping exists as a primitive, but a persistent protected-blob backend and DACL enforcement are not integrated into IdentityStore.
4. Parent-directory ownership, reparse-point/symlink handling, backup copies, crash recovery, and secure deletion need explicit review.
5. The certificate metadata model contains only an opaque key handle; it is not an OS key-store implementation and does not prove that a referenced key is protected.

## Required remediation sequence

- Complete and test the Rust SecretStore interface already started in `src/secret_store.rs`; verify nonce generation, key rotation, malformed-envelope handling, and authenticated context.
- Complete the Windows DPAPI adapter with a persistent protected-blob backend and strict DACL enforcement; add a Linux key provider using kernel keyring/TPM-backed or a documented protected service key. Never store the wrapping key beside the ciphertext.
- Add Windows DACL creation and verification for database, lock, temporary files, and parent directory; fail closed if ACLs are broader than the service identity and approved administrators.
- Add Linux ownership/mode and symlink/reparse-point protections; avoid following attacker-controlled paths.
- Test tampering, wrong key, missing key, nonce handling, rotation, permission denial, crash during atomic replace, and cross-platform recovery.
- Migrate existing plaintext JSON transactionally: preserve a recoverable backup under restricted permissions, encrypt and verify the new store, then retire the plaintext copy only after successful verification. Never silently fall back to plaintext.

## Release gate

Until the above controls and Linux/Windows tests pass, mark identity-store-at-rest protection as **not production-ready**. Existing Argon2id hashing and token-digest storage remain useful controls, but they do not replace encryption and OS ACL enforcement.
