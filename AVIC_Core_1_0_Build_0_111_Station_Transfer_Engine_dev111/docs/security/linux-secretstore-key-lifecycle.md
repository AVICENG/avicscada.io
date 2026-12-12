# Linux SecretStore key lifecycle

## Status

The Linux kernel user-keyring adapter is an initial runtime provider, not yet a persistent-at-rest key source for the AVIC IdentityStore database.

Linux kernel keyrings are volatile kernel objects. A key placed in a user keyring can disappear on reboot, keyring expiry, or administrative revocation. Therefore the kernel keyring adapter MUST NOT be treated as the only durable copy of a key that protects a persistent IdentityStore database.

## Required production startup flow

1. Provision a 256-bit data-encryption key during installation or authorized rotation; never generate a replacement because a lookup failed.
2. Persist the root/wrapping key using a durable platform trust anchor. Preferred Linux deployment is a TPM2-sealed secret delivered to the service through an authenticated systemd encrypted credential, with the service bound to the intended machine and service identity.
3. At service startup, verify credential ownership, access policy, machine binding, key identifier and expected key length. Fail closed on any mismatch.
4. The service calls `LinuxKernelKeyProvider::provision_from_systemd_credential(CREDENTIALS_DIRECTORY, key_id)`. The adapter opens the credential directory without following symlinks, requires it to be owned by the effective service UID or root, with no group/other permissions, opens the key file relative to that directory with `openat(O_NOFOLLOW)`, and requires a regular single-link file owned by the service UID or root, mode-private, and exactly 32 bytes; the service must also be able to read it. It then loads the key into the current user's kernel keyring. Keep key bytes out of the IdentityStore directory and its backups.
5. On shutdown, revoke or unlink the runtime key where supported. Kernel keyring cleanup is defense in depth, not a substitute for process memory zeroization.
6. During rotation, provision the new durable wrapped key first, retain the old key until every envelope has been re-encrypted and verified, then revoke it.

## Current implementation boundary

The linux_key_provider.rs module can explicitly provision and retrieve keys from the current service user's Linux kernel user keyring. Its open method requires an already-existing key and never creates one. Provisioning now applies a possessor-only permission mask limited to view/read/search; if the permission update fails, it best-effort revokes the new key and returns an error. The adapter does not grant group/other payload access and does not need key-payload write permission at runtime. It is useful as a runtime key provider/cache, but by itself does not survive reboot and does not satisfy the production persistence requirement.

The code now has a systemd credential ingestion adapter, but TPM2 sealing itself is still a deployment responsibility: the encrypted credential must be provisioned with an approved TPM2-backed systemd credential workflow and bound to the intended machine/service. The unit tests cover private file acceptance, group-readable rejection and symlink rejection. Production systemd unit configuration, TPM2 provisioning/recovery procedures, machine-binding validation, key rotation orchestration, and end-to-end reboot/recovery tests remain outstanding. Do not mark SecretStore/IdentityStore persistent encryption complete until those items and Linux/Windows integration tests pass.
