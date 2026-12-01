#!/usr/bin/env bash
set -euo pipefail

readonly EXPECTED_COMMIT="319bbd0bb36547992c0e1302fef278c6f49d0c80"
readonly RELEASE_TAG="v5.9.5.2"
readonly SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
readonly BUILD_ROOT="${AVIC_NETSNMP_BUILD_ROOT:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}/avic-net-snmp-5.9.5.2}"
readonly SOURCE_DIR="${BUILD_ROOT}/source"
readonly INSTALL_PREFIX="${BUILD_ROOT}/install"
readonly OPENSSL_PREFIX="${AVIC_NETSNMP_OPENSSL_PREFIX:-/usr}"
readonly JOBS="${AVIC_NETSNMP_BUILD_JOBS:-2}"

rm -rf "${BUILD_ROOT}"
mkdir -p "${BUILD_ROOT}"

git clone --quiet --depth 1 --branch "${RELEASE_TAG}" \
  https://github.com/net-snmp/net-snmp.git "${SOURCE_DIR}"

actual_commit="$(git -C "${SOURCE_DIR}" rev-parse HEAD)"
if [[ "${actual_commit}" != "${EXPECTED_COMMIT}" ]]; then
  printf 'Net-SNMP source pin mismatch: expected=%s actual=%s\n' \
    "${EXPECTED_COMMIT}" "${actual_commit}" >&2
  exit 10
fi

cd "${SOURCE_DIR}"
./configure \
  --prefix="${INSTALL_PREFIX}" \
  --with-openssl="${OPENSSL_PREFIX}" \
  --without-perl-modules \
  --disable-embedded-perl \
  --disable-agent \
  --disable-applications \
  --disable-manuals \
  --disable-scripts \
  --disable-mibs

make -j"${JOBS}"
make install

NETSNMP_CONFIG="${INSTALL_PREFIX}/bin/net-snmp-config"
if [[ ! -x "${NETSNMP_CONFIG}" ]]; then
  echo "net-snmp-config was not installed by the source build" >&2
  exit 11
fi

read -r -a SNMP_CFLAGS <<< "$("${NETSNMP_CONFIG}" --cflags)"
read -r -a SNMP_LIBS <<< "$("${NETSNMP_CONFIG}" --libs)"

"${CC:-cc}" -std=c11 "${SNMP_CFLAGS[@]}" \
  "${SCRIPT_DIR}/snmp_usm_build_probe.c" \
  "${SNMP_LIBS[@]}" \
  -o "${BUILD_ROOT}/snmp-usm-build-probe"

"${BUILD_ROOT}/snmp-usm-build-probe"
printf 'netsnmp_source_commit=%s\n' "${actual_commit}"
