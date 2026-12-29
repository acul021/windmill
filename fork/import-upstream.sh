#!/usr/bin/env bash
# Import an upstream release, without its proprietary code, as one commit on `vendor`.
# Usage: fork/import-upstream.sh v1.922.2     then: git merge vendor
set -euo pipefail
tag=${1:?usage: import-upstream.sh TAG}
repo=$(git rev-parse --show-toplevel)
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
venv=${WINDMILL_STRIP_VENV:-$HOME/.cache/windmill-strip-venv}
cd "$repo"

git fetch --quiet upstream
source_commit=$(git rev-parse --verify "refs/upstream-tags/$tag^{commit}")

if ! "$venv/bin/python" -c 'import tree_sitter, tree_sitter_rust' 2>/dev/null; then
  python3 -m venv "$venv"
  "$venv/bin/pip" install --quiet -r "$here/requirements.txt"
fi
[ -d "$here/node_modules/svelte" ] || npm ci --silent --ignore-scripts --prefix "$here"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export GIT_INDEX_FILE="$tmp/index"
git read-tree "$source_commit"
git checkout-index --all --prefix="$tmp/tree/"

"$venv/bin/python" "$here/strip_rust.py" "$tmp/tree/backend"
node "$here/strip_frontend.mjs" "$tmp/tree/frontend/src"
# Upstream's CI needs its private repository, and these scripts fetch code from it.
rm -rf "$tmp/tree/.github/workflows" "$tmp/tree/backend/ee-repo-ref.txt" \
  "$tmp/tree/backend/substitute_ee_code.sh" "$tmp/tree/backend/write_latest_ee_ref.sh"
# Integration tests that were proprietary as a whole are empty files now.
find "$tmp/tree/backend" -path '*/tests/*.rs' -type f ! -exec grep -q '[^[:space:]]' {} \; -delete

"$venv/bin/python" "$here/strip_rust.py" --check "$tmp/tree/backend"
node "$here/strip_frontend.mjs" --check "$tmp/tree/frontend/src"

git --work-tree="$tmp/tree" add --all --force
tree=$(git write-tree)
parent=$(git rev-parse --verify --quiet refs/heads/vendor || true)
if [ -n "$parent" ] && [ "$(git rev-parse "$parent^{tree}")" = "$tree" ]; then
  echo "vendor already holds $tag"
  exit 0
fi
commit=$(git commit-tree "$tree" ${parent:+-p "$parent"} \
  -m "Import Windmill $tag without proprietary code" -m "Upstream commit: $source_commit")
git update-ref refs/heads/vendor "$commit" ${parent:+"$parent"}
echo "vendor is now $tag ($(git rev-parse --short "$commit")). Next: git merge vendor"
