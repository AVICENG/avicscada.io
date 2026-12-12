# Windows IdentityStore ACL contract

Status: Windows production IdentityStore is fail-closed pending native DACL enforcement. This document is a design contract, not evidence that enforcement is implemented.

## Security boundary

The encrypted IdentityStore is security-sensitive even though AES-256-GCM protects database contents. Its ciphertext, lock file, migration backup, temporary replacement file, and containing directory must not be writable or replaceable by an untrusted local user.

## Required ACL policy

- The file owner must be the effective service account SID. A mismatch is a hard error.
- The DACL must be present, non-null, valid, and protected from unintended parent inheritance.
- Allow entries may grant access only to the effective service account, LocalSystem, and the local Administrators group. Any other allow ACE, unknown ACE form, malformed ACL, or unresolved SID is a hard error.
- The service account needs the access required by the operation. SYSTEM and Administrators may retain full control for platform administration and recovery.
- A broad Everyone, Authenticated Users, Users, Interactive, or other principal grant is rejected. Deny ACEs do not compensate for an over-broad allow ACE.
- Verification must use the already-open file handle, not a path-only check, to avoid checking one object and then operating on a replaced object.

## Objects covered

The same policy applies to the identity database, store lock file, migration backup, atomic-replacement temporary file, and parent directory.

The parent directory must prevent untrusted principals from creating, deleting, renaming, or replacing entries. Reparse points must be rejected or resolved and pinned safely before any sensitive operation.

## Creation and replacement sequence

- Validate the parent directory handle and its security descriptor before opening or creating store objects.
- Create new files with restrictive security attributes where supported. Before writing any identity data or key-derived plaintext, apply and verify the required DACL on the opened handle.
- Re-check the DACL on the same handle before use.
- For atomic replacement, verify the temporary file handle before writing, flush file contents, replace the target without following reparse points, and verify the resulting target.
- Migration backups use create-new semantics, receive the restrictive DACL before the first plaintext byte is written, and are flushed before source replacement.
- Any ACL API failure, unexpected ACE, owner mismatch, or reparse ambiguity fails closed.

## Required Windows tests

- Accept the service SID plus SYSTEM and Administrators.
- Reject Everyone, Users, Authenticated Users, Interactive, and unknown allow ACEs.
- Reject absent/null DACL, malformed ACL, owner mismatch, and unsupported ACE types.
- Reject a writable or replaceable parent directory for an untrusted principal.
- Verify database, lock, backup, and temporary files each receive the policy before sensitive writes.
- Reject file and directory reparse-point substitution.
- Verify migration failure leaves the source unchanged and backup protected.
- Exercise atomic replacement and crash recovery on NTFS.
- Run all tests under a non-elevated service identity; do not rely only on an administrator test process.

## Current implementation gap

The previous permissive non-Unix fallback has been removed from production builds. Production non-Unix builds now reject IdentityStore access until native handle-based owner/SID and DACL verification exists. A minimal regular-file check remains only in test binaries to keep isolated unit fixtures usable; it is not a security test and cannot be counted as acceptance. The Windows production sync_directory path now fails explicitly instead of returning a false success; the test-only path remains a fixture stub and is not evidence of durability. Native Windows directory flushing, parent-directory protection, restrictive ACL creation, handle-based DACL verification for this IdentityStore, reparse-point handling, and Windows durability/security tests remain unimplemented. Therefore Windows production IdentityStore is deliberately unavailable rather than silently insecure.