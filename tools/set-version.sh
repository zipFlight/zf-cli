#!/usr/bin/env bash
# Sets the version of ZipFlight everywhere it is written, or checks that a tag matches it.
#
#   tools/set-version.sh 0.2.2            # write it; then commit, tag v0.2.2 and push both
#   tools/set-version.sh --check v0.2.2   # fail unless every place says 0.2.2 (release pipeline)
#
# The places: the workspace's Cargo.toml (all crates take theirs from it), the app's
# tauri.conf.json (the installers' file names come from it) and the app's package.json, plus
# the two lock files. A release tagged without this keeps the old number in its file names
# and in what the app reports.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

in_cargo() { sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1; }
in_json() { sed -n 's/^  "version": "\(.*\)",\{0,1\}$/\1/p' "$1" | head -n 1; }

if [ "${1:-}" = "--check" ]; then
  want="${2#v}"
  [ -n "$want" ] || { echo "usage: tools/set-version.sh --check <tag>" >&2; exit 2; }
  bad=0
  for place in "Cargo.toml:$(in_cargo)" "app/src-tauri/tauri.conf.json:$(in_json app/src-tauri/tauri.conf.json)" "app/package.json:$(in_json app/package.json)"; do
    file="${place%%:*}"; has="${place#*:}"
    if [ "$has" != "$want" ]; then
      echo "$file says $has, the tag says $want" >&2
      bad=1
    fi
  done
  if [ "$bad" = 1 ]; then
    echo "Run tools/set-version.sh $want, commit, and move the tag to that commit." >&2
    exit 1
  fi
  echo "version $want everywhere"
  exit 0
fi

new="${1:-}"
case "$new" in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) echo "usage: tools/set-version.sh <version like 0.2.2>   or   --check <tag>" >&2; exit 2 ;;
esac
old="$(in_cargo)"
[ -n "$old" ] || { echo "no version found under [workspace.package] in Cargo.toml" >&2; exit 1; }

sed -i '/^\[workspace\.package\]/,/^\[/s/^version = ".*"/version = "'"$new"'"/' Cargo.toml
sed -i 's/^  "version": ".*"\(,\{0,1\}\)$/  "version": "'"$new"'"\1/' app/src-tauri/tauri.conf.json
(cd app && npm version "$new" --no-git-tag-version --allow-same-version >/dev/null)
cargo update --workspace --quiet

"${BASH_SOURCE[0]}" --check "$new"
echo "was $old. Next:"
echo "  git commit -am \"Version $new\" && git push"
echo "  git tag v$new && git push origin v$new"
