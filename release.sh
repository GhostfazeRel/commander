#!/bin/sh
# Publishes a new version; every installed Commander then offers it. Usage: ./release.sh 0.2.0
# To publish later, add a time: ./release.sh 0.2.0 "12 hours" or "friday 18:00". GitHub waits, so this PC can be off
# once it says "Signed", after about 25 minutes.
# The code itself is public right away; only the release and its update prompt wait.
# First describe the version in CHANGELOG.md; people see that list in the update prompt.
# GitHub builds and tests it on Linux and Windows, and only makes the release if everything passes.
set -e
cd "$(dirname "$0")"
[ $# -eq 1 ] || [ $# -eq 2 ] || { echo "Usage: ./release.sh VERSION [TIME]"; exit 1; }
echo "$1" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "The version must look like 0.2.0"; exit 1; }
[ -f "${COMMANDER_KEY:-$HOME/.local/share/commander-signing/key.pem}" ] || { echo "The signing key is missing, see sign.sh."; exit 1; }
[ "$(git branch --show-current)" = main ] || { echo "Switch to the main branch first."; exit 1; }
notes="$(awk -v v="## $1" '/^## /{on = ($0 == v); next} on' CHANGELOG.md)"
echo "$notes" | grep -qE '^[+=-] ' || { echo "Add a \"## $1\" list to CHANGELOG.md first."; exit 1; }
wait=0
if [ -n "$2" ]; then
    at="$(date -d "$2" +%s)" || exit 1
    wait=$(( (at - $(date +%s)) / 60 - 23 )) # GitHub starts counting after its tests, which take about 23 minutes
    [ "$wait" -ge 1 ] && [ "$wait" -le 43200 ] || { echo "Pick a time between 25 minutes and 30 days from now."; exit 1; }
fi
sed -i "s/^version = \".*\"/version = \"$1\"/" Cargo.toml
cargo test
git add -A
git commit --allow-empty -m "Commander $1" -m "$notes"
git tag "v$1"
gh api -X PUT repos/GhostfazeRel/commander/environments/release -F wait_timer="$wait" --silent
git push --atomic origin main "v$1"
[ "$wait" -eq 0 ] || echo "It comes out around $(date -d "@$at" "+%A %H:%M"), if the tests pass."
echo "Watch it here: https://github.com/GhostfazeRel/commander/actions"
./sign.sh "$1"
