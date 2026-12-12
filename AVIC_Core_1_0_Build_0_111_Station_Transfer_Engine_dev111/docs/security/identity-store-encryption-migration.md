# IdentityStore encrypted-at-rest migration contract

## Objective

Move the Rust IdentityStore from plaintext JSON to a versioned AES-256-GCM envelope without losing accounts, role assignments, session revocation state, or the ability to recover after an interrupted migration.

## Required file format

The database file must have an unambiguous fixed magic and format version followed by a serialized encrypted envelope. The envelope contains only public metadata (format version, key identifier, nonce, ciphertext). The serialized IdentityDatabase is plaintext only in process memory and must be held in zeroizing buffers where practical. The AEAD associated-data context must bind the ciphertext to a stable installation identity and logical store purpose; it must not depend on a mutable path that changes during an ordinary installation move.

## Open behavior

1. Acquire the existing exclusive store lock using no-follow semantics and verify the opened file and parent directory security before reading.
2. Inspect the file magic before deserializing. A recognized encrypted file requires the exact key identifier to be available. Missing key, wrong key, malformed envelope, unsupported version, or authentication failure is a hard error.
3. Never create a new empty database when a file exists but cannot be decrypted.
4. A plaintext legacy JSON file may be accepted only by an explicit migration entry point. The normal production open path must reject plaintext after the migration window is closed.
5. Never silently fall back from encrypted to plaintext mode.

## Transactional migration

1. Require an explicit administrative migration command and a verified backup destination on the same protected storage boundary.
2. Acquire the store lock; verify source is a regular file, owned by the service identity, and protected by restrictive parent/file permissions or Windows DACL.
3. Read and validate the complete legacy JSON database; do not mutate the source.
4. Create a restricted backup with exclusive creation. Flush file data and parent directory; verify backup can be read and validated.
5. Encrypt the complete database using the active key and stable AAD context. Write a new temporary file in the same directory with exclusive creation and restrictive permissions/DACL.
6. Flush the temporary file, reopen it through the normal encrypted decoder, authenticate it, deserialize it, and compare the complete logical database with the source.
7. Atomically replace the live file. Flush the containing directory. Reopen through the normal production open path and verify again.
8. Retain the restricted backup until an explicit retention policy permits retirement. Never delete the only known-good plaintext source before the encrypted replacement is verified and the backup is confirmed.

## Crash recovery

A crash before atomic replacement leaves the original database intact and may leave a temporary file that can be safely quarantined. A crash after replacement leaves the encrypted database as the authoritative file and the verified backup available. Recovery must never guess which key to use or initialize an empty database. Temporary files must be ignored by normal open and cleaned only after validating their ownership and naming pattern.

## Rotation

The provider must retain old key IDs while any database envelope references them. Rotation is a two-phase operation: provision new key and write/verify new envelope, then switch active key metadata. Retire an old key only after every encrypted artifact using it has been inventoried and re-encrypted or explicitly retained under a documented retention policy.

## Platform requirements

- Linux: durable machine-bound key unsealing (TPM2-backed systemd credential or equivalent) feeds the service key into the kernel keyring. The keyring alone is volatile and is not the durable root of trust. Verify service UID, parent directory ownership/mode, regular files, no symlink traversal, and atomic replacement.
- Windows: DPAPI CurrentUser wrapping under the dedicated AVIC service identity; create and verify restrictive DACLs on the database, lock, temporary files, backup, and parent directory. Fail closed if ACL verification fails. Do not silently switch to LocalMachine scope.
- Both: zeroize key/plaintext buffers, enforce size limits, test wrong/missing keys, tampering, interrupted writes, restore, migration rollback, and rotation on supported OS CI.

## Completion gate

The migration is not complete until normal IdentityStore open uses encrypted envelopes by default, the plaintext path is limited to explicit migration, the platform key providers are durable and access-controlled, and Linux plus Windows integration tests cover all failure and recovery cases. A primitive-level AES-GCM unit test is not evidence of encrypted IdentityStore persistence.

## Current implementation status (PR #257, unaccepted)

Implemented in the current branch:
- `IdentityStore::open_encrypted` reads and writes the `AVICIDB1` AES-256-GCM envelope.
- Existing plaintext is rejected by encrypted open; encrypted data is rejected by the legacy plaintext-only open.
- The envelope AAD binds the database to the installation identifier and IdentityStore purpose.
- `IdentityStore::migrate_plaintext_to_encrypted` is an explicit migration operation. It requires source and backup in the same directory, refuses to overwrite an existing backup, validates the source, writes and flushes a restricted backup, reopens and validates that backup, verifies the encrypted payload by decrypting and comparing it, then atomically replaces the source and reopens the encrypted store.
- Unit tests cover encrypted persistence/reopen, plaintext rejection, tampering, installation-context mismatch, successful migration and backup collision.

Still not accepted / not production-complete:
- The legacy plaintext `IdentityStore::open` method is now compiled only for `avic-security-core` unit tests; production builds cannot call it. The Engineering Host authenticator tests now use `open_encrypted`. Production service wiring must still be verified before deployment.
- Linux kernel keyring is volatile and still needs a durable TPM2/systemd credential provisioning path.
- Windows DPAPI primitive exists, but a persistent provider and restrictive DACL creation/verification for database, lock, backup and parent directory are not integrated.
- Windows directory durability and reparse-point protections need platform implementation and tests.
- Crash-injection, backup-restore, key rotation and cross-platform migration tests remain outstanding.
- CI for the exact latest PR HEAD must pass before these changes can be accepted.

The implementation above is a code slice, not a claim of full production readiness or Niagara 5 security parity.
