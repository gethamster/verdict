#!/usr/bin/env bash
# Verify contract/ against contract/MANIFEST.sha256 (D-022).
#   scripts/verify-contract.sh           # verify (CI)
#   scripts/verify-contract.sh --update  # regenerate; maintainer only, after approving a contract change
set -euo pipefail
cd "$(dirname "$0")/.."
list() { find contract -type f ! -name MANIFEST.sha256 | LC_ALL=C sort; }
if [[ "${1:-}" == "--update" ]]; then
  list | xargs sha256sum > contract/MANIFEST.sha256
  echo "updated contract/MANIFEST.sha256 ($(wc -l < contract/MANIFEST.sha256) files)"; exit 0
fi
sha256sum --check --strict --quiet contract/MANIFEST.sha256
diff <(list) <(awk '{print $2}' contract/MANIFEST.sha256 | LC_ALL=C sort) >/dev/null \
  || { echo "FAIL: files added/removed under contract/ without manifest update" >&2; exit 1; }
echo "contract OK: $(wc -l < contract/MANIFEST.sha256) files match MANIFEST.sha256"
