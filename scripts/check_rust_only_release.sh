#!/usr/bin/env bash
# Reject Python artifacts from an AVIC release staging directory.
# Usage: scripts/check_rust_only_release.sh <staging-directory>
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 <staging-directory>" >&2
  exit 2
fi

stage="$1"
if [[ ! -d "$stage" ]]; then
  echo "Release staging directory does not exist: $stage" >&2
  exit 2
fi

failed=0
while IFS= read -r -d '' path; do
  echo "Forbidden Python artifact in release: $path" >&2
  failed=1
done < <(find "$stage" -type f \(
  -name '*.py' -o -name '*.pyc' -o -name '*.pyo' -o \
  -name '*.whl' -o -name 'pyproject.toml' -o -name 'setup.py' -o \
  -name 'setup.cfg' -o -name 'requirements.txt' -o \
  -name 'Pipfile' -o -name 'poetry.lock' -o -name 'uv.lock' \
\) -print0)

while IFS= read -r -d '' path; do
  echo "Forbidden Python package directory in release: $path" >&2
  failed=1
done < <(find "$stage" -type d \(
  -name '__pycache__' -o -name 'avic_core' -o -name 'site-packages' \
\) -print0)

if [[ "$failed" -ne 0 ]]; then
  echo "Rust-only release check FAILED." >&2
  exit 1
fi

echo "Rust-only release check passed: no Python runtime/package artifacts found."
