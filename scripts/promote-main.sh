#!/usr/bin/env bash
# Fast-forward main to the newest release tag once that release is on crates.io,
# PyPI and ed-swift. Exits 0 without pushing while any of them is still missing.
#
#   TAG=vX.Y.Z  check this tag instead of the newest one
#   DRY_RUN=1   report what would happen, push nothing
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
git fetch --quiet --tags origin main

tag="${TAG:-$(git tag --list 'v*' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sort -V | tail -n 1)}"
version="${tag#v}"
commit="$(git rev-parse --verify "$tag^{commit}")"
echo "Release $tag at $commit"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/src"
git archive "$commit" | tar -x -C "$work/src"

# The crate list comes from the tagged source, so a new crate is covered.
cargo metadata --no-deps --format-version 1 --manifest-path "$work/src/Cargo.toml" \
  | python3 -c 'import json,sys
for p in json.load(sys.stdin)["packages"]:
    if p["publish"] != []:
        print(p["name"], p["version"])' > "$work/crates.txt"
test -s "$work/crates.txt"

missing=0
while read -r name crate_version; do
  status=0
  python3 scripts/crates-io-published.py "$crate_version" --crate "$name" || status=$?
  case "$status" in
    0) ;;
    1) missing=1 ;;
    *) exit "$status" ;;
  esac
done < "$work/crates.txt"

# Five wheels and one sdist, the same count release-sdk-python.yml uploads.
files="$(curl -fsS "https://pypi.org/pypi/edagents/$version/json" 2>/dev/null \
  | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["urls"]))' 2>/dev/null || echo 0)"
echo "PyPI has $files of 6 files for edagents $version"
[ "$files" -ge 6 ] || missing=1

# The tag on ed-swift is the last thing the Swift release pushes.
swift_tags="$(git ls-remote --tags https://github.com/edagents/ed-swift.git "refs/tags/$tag")"
if [ -n "$swift_tags" ]; then
  echo "ed-swift has $tag"
else
  echo "ed-swift does not have $tag yet"
  missing=1
fi

if [ "$missing" -ne 0 ]; then
  echo "$tag is not fully published; leaving main alone."
  exit 0
fi

if git merge-base --is-ancestor "$commit" origin/main; then
  echo "main already contains $tag."
  exit 0
fi
if ! git merge-base --is-ancestor origin/main "$commit"; then
  echo "::error::main has commits that $tag does not; bring them onto development first."
  exit 1
fi

if [ -n "${DRY_RUN:-}" ]; then
  echo "Would fast-forward main to $tag."
  exit 0
fi
# Never forced: git rejects the push if main moved in the meantime.
git push origin "$commit:refs/heads/main"
