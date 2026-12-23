# Engineering Host identity provisioning

The Engineering Host never creates a default account and exposes no HTTP
bootstrap endpoint. The first installation administrator is created by the
separate offline `avic-identity-provision` executable.

## One-time bootstrap

1. Stop the Engineering Host process.
2. Create the identity-store parent directory with owner-only access. On Linux,
   use mode `0700`; the provisioner refuses a parent directory that grants
   group or other access.
3. Run the provisioner with the same identity-store path that will be supplied
   to the Host as `AVIC_IDENTITY_STORE`.
4. Supply the initial password through stdin from a secret manager or another
   protected pipe. The tool refuses interactive terminal input and never
   accepts the password as an argument or environment variable.
5. Restart Engineering Host.

Arguments, in order:

`identity-store-path installation-id user-id username display-name timestamp-rfc3339`

Example shape (replace every placeholder with deployment-owned values):

```sh
install -d -m 0700 /var/lib/avic/identity
secret-manager-read INITIAL_AVIC_ADMIN_PASSWORD | \
  avic-identity-provision \
    /var/lib/avic/identity/identity.json \
    <installation-id> <user-id> <username> <display-name> \
    2026-12-23T12:00:00Z
```

The operation commits the user and an Installation-scoped
`system_administrator` role assignment in one identity-store transaction.
It refuses to run if any user, role assignment or session already exists.
A second invocation cannot create another bootstrap administrator.

The password is hashed by Security Core using Argon2id. The plaintext is not
written to the identity database or logs; the provisioner clears its input
buffer before returning. Protect the secret-manager pipe and remove temporary
secret material according to the deployment's secret-handling policy.

This is an offline installation procedure, not a recovery or permanent
backdoor. If the identity store is lost or corrupt, restore it from a trusted
backup or use the separately governed recovery procedure; do not delete the
store to re-enable bootstrap.
