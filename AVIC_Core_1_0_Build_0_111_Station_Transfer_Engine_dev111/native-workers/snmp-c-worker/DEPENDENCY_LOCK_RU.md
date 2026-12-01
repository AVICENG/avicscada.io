# SNMP C Worker — dependency lock (DEV324)

Статус: **dependency pin задан; reproducible build acceptance ожидает CI**.

| Поле | Зафиксированное значение |
|---|---|
| Upstream | https://github.com/net-snmp/net-snmp |
| Release tag | `v5.9.5.2` |
| Annotated tag object | `0e1c83b233d7baa2fde9081046afae96108aa45a` |
| Source commit | `319bbd0bb36547992c0e1302fef278c6f49d0c80` |
| Required crypto backend | OpenSSL; USM SHA-256 + AES-128 must be available |
| Targets | Ubuntu Linux x64; Windows 2025 UCRT64 x64 |
| Build mode | Source build in CI; no host-installed Net-SNMP binary/library |

## Trust and verification

GitHub API reports the annotated tag signature as `unknown_key`. The tag is therefore **not treated as cryptographically verified by this repository**. The immutable commit is pinned for reproducibility, but before packaging/release a maintainer must verify the upstream PGP signature against a trusted fingerprint obtained independently from upstream. CI's commit equality check is not a signature verification.

## Security rationale

Do not use Net-SNMP 5.9.4 as the baseline. Upstream 5.9.5 includes security fixes for a critical specially crafted TRAP handling issue (CVE-2025-68615); 5.9.5.2 includes subsequent build fixes. The AVIC Worker will not implement a TRAP receiver in Milestone A, but the protocol library must still be kept on a supported security baseline.

## Build gate

`ci/build-net-snmp.sh` must:
1. Clone the exact release tag and assert the resulting source commit equals the lock above.
2. Configure and build from source with OpenSSL enabled.
3. Install only into a job-local prefix.
4. Compile and run `ci/snmp_usm_build_probe.c` using the freshly built `net-snmp-config`.
5. Prove that USM SHA-256 and AES-128 algorithms are available at runtime.

No dependency is considered accepted until both Linux and Windows jobs pass on the exact HEAD. This gate does not claim that the AVIC SNMP Worker itself exists or is production-ready.

## License and SBOM

Before distribution, inspect upstream `COPYING`, record the exact linked Net-SNMP components and OpenSSL version in the AVIC SBOM, and preserve required license/notice text in the driver package. Do not bundle unused Net-SNMP applications or agent components in the AVIC Worker package.
