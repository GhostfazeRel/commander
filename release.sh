#!/bin/sh
# Publishes a new version; every installed Commander then offers it. Usage: ./release.sh 0.2.0
# First describe the version in CHANGELOG.md; people see that list in the update prompt.
# GitHub builds and tests it on Linux and Windows, and only makes the release if everything passes.
set -e
cd "$(dirname "$0")"
[ $# -eq 1 ] || { echo "Usage: ./release.sh VERSION"; exit 1; }
echo "$1" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "The version must look like 0.2.0"; exit 1; }
[ "$(git branch --show-current)" = main ] || { echo "Switch to the main branch first."; exit 1; }
notes="$(awk -v v="## $1" '/^## /{on = ($0 == v); next} on' CHANGELOG.md)"
echo "$notes" | grep -qE '^[+=-] ' || { echo "Add a \"## $1\" list to CHANGELOG.md first."; exit 1; }
sed -i "s/^version = \".*\"/version = \"$1\"/" Cargo.toml
cargo test
git add -A
git commit --allow-empty -m "Commander $1" -m "$notes"
git tag "v$1"
git push --atomic origin main "v$1"
echo "Watch it here: https://github.com/GhostfazeRel/commander/actions"
