#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 || ! -d "$1" ]]; then
  echo "usage: check_rust_only_release.sh <release-staging-directory>" >&2
  exit 64
fi

stage_root=$(cd "$1" && pwd -P)
violations=0

report() {
  printf 'forbidden release artifact: %s\n' "$1" >&2
  violations=1
}

while IFS= read -r -d '' path; do
  report "$path"
done < <(
  find "$stage_root" -type f \( \
    -iname '*.py' -o \
    -iname '*.pyc' -o \
    -iname '*.pyo' -o \
    -iname '*.pyd' -o \
    -iname '*.pyz' -o \
    -iname '*.whl' -o \
    -iname '*.egg' -o \
    -iname 'python' -o \
    -iname 'python3' -o \
    -iname 'python.exe' -o \
    -iname 'pythonw.exe' -o \
    -iname 'pip' -o \
    -iname 'pip3' -o \
    -iname 'pip.exe' -o \
    -iname 'pytest' -o \
    -iname 'pytest.exe' -o \
    -name 'pyproject.toml' -o \
    -name 'setup.py' -o \
    -name 'setup.cfg' -o \
    -name 'requirements.txt' -o \
    -name 'requirements-*.txt' -o \
    -name 'requirements_*.txt' -o \
    -name 'Pipfile' -o \
    -name 'Pipfile.lock' -o \
    -name 'poetry.lock' -o \
    -name 'uv.lock' -o \
    -name 'tox.ini' -o \
    -name 'pytest.ini' -o \
    -name '.python-version' \
  \) -print0
)

while IFS= read -r -d '' path; do
  report "$path/"
done < <(
  find "$stage_root" -type d \( \
    -name '__pycache__' -o \
    -name '.venv' -o \
    -name 'venv' -o \
    -name 'site-packages' -o \
    -name '*.dist-info' -o \
    -name '*.egg-info' -o \
    -name '.pytest_cache' \
  \) -print0
)

if (( violations != 0 )); then
  echo "Rust-only release check FAILED." >&2
  exit 1
fi

echo "Rust-only release check passed: $stage_root"
