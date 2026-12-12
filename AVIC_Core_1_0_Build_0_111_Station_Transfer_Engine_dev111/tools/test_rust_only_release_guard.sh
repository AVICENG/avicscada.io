#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
checker="$script_dir/check_rust_only_release.sh"
tmp_root=$(mktemp -d)
trap 'rm -rf "${tmp_root}"' EXIT

clean="$tmp_root/clean"
mkdir -p "$clean/bin" "$clean/web" "$clean/lib"
touch "$clean/bin/avic-engineering-host" "$clean/web/index.html" "$clean/lib/worker.dll"
bash "$checker" "$clean"

expect_rejected() {
  local name="$1"
  local relative_path="$2"
  local fixture="$tmp_root/$name"
  mkdir -p "$(dirname "$fixture/$relative_path")"
  : > "$fixture/$relative_path"
  if bash "$checker" "$fixture" >/dev/null 2>&1; then
    echo "expected release guard to reject $name ($relative_path)" >&2
    exit 1
  fi
}

expect_rejected python-source "app/main.py"
expect_rejected python-bytecode "app/__pycache__/module.pyc"
expect_rejected python-wheel "dist/avic_core.whl"
expect_rejected python-manifest "pyproject.toml"
expect_rejected python-requirements "requirements-prod.txt"

site_packages="$tmp_root/site-packages"
mkdir -p "$site_packages/lib/site-packages"
if bash "$checker" "$site_packages" >/dev/null 2>&1; then
  echo "expected release guard to reject site-packages directory" >&2
  exit 1
fi

echo "Rust-only release guard tests passed."
