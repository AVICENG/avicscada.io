# AVIC Identity Store — Security Hardening Review

Status: source review plus initial AES-GCM primitive added; OS key-provider integration and durable-store integration remain unimplemented.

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
2. **The identity database is serialized as plaintext JSON.** Password hashes and session digests are not plaintext credentials, but account metadata and role assignments are not encrypted at rest here.
3. **AES-256-GCM SecretStore integration is not present in this crate's current dependency list or this reviewed module.** Do not claim that identity data or TLS private keys are protected by AVIC SecretStore until an actual implementation and tests prove it.
4. Parent-directory ownership, reparse-point/symlink handling, backup copies, crash recovery, and secure deletion need explicit review.
5. The certificate metadata model contains only an opaque key handle; it is not an OS key-store implementation and does not prove that a referenced key is protected.

## Required remediation sequence

- Complete and test the Rust SecretStore interface already started in `src/secret_store.rs`; verify nonce generation, key rotation, malformed-envelope handling, and authenticated context.
- Implement a production key provider that keeps encryption keys outside the encrypted database: use OS-protected key storage (Windows DPAPI/CNG or an approved service identity; Linux kernel keyring/TPM-backed or a documented protected service key). Never store the wrapping key beside the ciphertext.
- Add Windows DACL creation and verification for database, lock, temporary files, and parent directory; fail closed if ACLs are broader than the service identity and approved administrators.
- Add Linux ownership/mode and symlink/reparse-point protections; avoid following attacker-controlled paths.
- Test tampering, wrong key, missing key, nonce handling, rotation, permission denial, crash during atomic replace, and cross-platform recovery.
- Migrate existing plaintext JSON transactionally: preserve a recoverable backup under restricted permissions, encrypt and verify the new store, then retire the plaintext copy only after successful verification. Never silently fall back to plaintext.

## Release gate

Until the above controls and Linux/Windows tests pass, mark identity-store-at-rest protection as **not production-ready**. Existing Argon2id hashing and token-digest storage remain useful controls, but they do not replace encryption and OS ACL enforcement.
